//! The engine: the live index generation, the embedder, the indexer thread, and the search of DESIGN §7.1.
//! A query takes the current generation once (an `Arc`) and never waits for indexing.

use crate::config::Context;
use crate::embed::{EmbedKind, Embedder};
use crate::extract::pool::{Isolation, Pool};
use crate::extract::{EXTRACTOR_VERSION, Limits};
use crate::indexer::{self, Outcome, Progress};
use crate::kindex::KIndex;
use crate::rank::{self, Parts, Scored};
use crate::store::{Catalog, Store};
use crate::vindex::VecIndex;
use crate::workspace::WorkspaceStore;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

pub struct Generation {
    pub n: u64,
    pub cat: Catalog,
    /// chunk → (doc, start, end) byte range into the document's text.
    pub chunks: Vec<(u32, u32, u32)>,
    pub vec: Option<Arc<VecIndex>>,
    pub kidx: KIndex,
    pub by_id: HashMap<String, u32>,
}

impl Generation {
    /// Load and verify the live generation (cheap checksums, DESIGN §4.3).
    pub fn load(store: &Store, hnsw_min: usize) -> Result<Option<Generation>, String> {
        let Some(n) = store.current() else { return Ok(None) };
        let dir = store.gen_dir(n);
        let cat = Store::read_catalog(&dir)?;
        let cb = std::fs::read(dir.join("chunks.bin")).map_err(|e| format!("chunks: {e}"))?;
        if Store::bytes_sum(&cb) != cat.chunks_sum || cb.len() != cat.n_chunks * 12 {
            return Err("chunks.bin checksum mismatch".into());
        }
        let chunks: Vec<(u32, u32, u32)> = cb
            .as_chunks::<12>()
            .0
            .iter()
            .map(|c| {
                let u = |o: usize| u32::from_le_bytes([c[o], c[o + 1], c[o + 2], c[o + 3]]);
                (u(0), u(4), u(8))
            })
            .collect();
        let vec = if cat.embedder.is_some() {
            let vb = std::fs::read(dir.join("vectors.f32")).map_err(|e| format!("vectors: {e}"))?;
            if vb.len() != cat.n_chunks * cat.dim * 4 || Store::bytes_sum(&vb) != cat.vectors_sum {
                return Err("vectors.f32 checksum mismatch".into());
            }
            let data: Vec<f32> =
                vb.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            let v = Arc::new(VecIndex::new(cat.dim, data, chunks.iter().map(|c| c.0).collect()));
            v.maybe_build_hnsw(hnsw_min);
            Some(v)
        } else {
            None
        };
        let kidx = KIndex::open(&dir.join("bm25")).map_err(|e| format!("bm25: {e}"))?;
        let by_id = cat.docs.iter().enumerate().map(|(i, d)| (d.id.clone(), i as u32)).collect();
        Ok(Some(Generation { n, cat, chunks, vec, kidx, by_id }))
    }

    pub fn chunk_text<'a>(&self, text: &'a str, chunk: u32) -> &'a str {
        let (_, s, e) = self.chunks.get(chunk as usize).copied().unwrap_or((0, 0, 0));
        text.get(s as usize..e as usize).unwrap_or("")
    }
}

/// The first wait before the vectors are tried again after the model failed during a run.
pub const EMBED_RETRY_SECONDS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The desktop, the CLI, the UI: everything Georg may see.
    Desktop,
    /// Claude over MCP: no private roots, short snippets (DESIGN §9.3).
    Mcp,
}

#[derive(Debug, Clone)]
pub struct SearchReq {
    pub query: String,
    pub limit: usize,
    pub kinds: Option<Vec<String>>,
    pub roots: Option<Vec<String>>,
    pub since: Option<i64>,
    pub caller: Caller,
    pub deadline: Duration,
    /// Documents to leave out (dismissed in the workspace).
    pub hidden: Vec<String>,
    /// Force this document into the candidates (`context_explain`).
    pub force_doc: Option<u32>,
    /// CX-3: the documents of the open workspace (the anchors of `C`); empty for a plain search, whose
    /// anchors are the documents opened after similar queries.
    pub anchors: Vec<String>,
}

/// The candidates of one search and their ranks in the vector and the keyword list.
struct Candidates {
    cands: HashMap<u32, Hit>,
    v_rank: HashMap<u32, usize>,
    b_rank: HashMap<u32, usize>,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub doc: u32,
    pub parts: Parts,
    pub s: f32,
    pub matching: u32,
    pub cos: Option<f32>,
    pub bm25: f32,
    pub v_chunk: Option<u32>,
    pub b_chunk: Option<u32>,
    pub gate: bool,
    /// CX-3: what learning added (`A`, the strongest anchor) and the dismissal count `D`.
    pub co: crate::learn::CoUse,
    pub d: f32,
}

#[derive(Debug, Clone, Default)]
pub struct SearchOut {
    pub hits: Vec<Hit>,
    pub partial: Option<String>,
    pub took_ms: u64,
    pub embedder: Option<String>,
    pub weights: Option<rank::Weights>,
    pub candidates: usize,
    /// The query as learning knows it (hash, vector), for the search event.
    pub qkey: Option<crate::learn::QKey>,
}

/// Where the engine extracts.
pub enum Worker {
    /// In child processes of the binary that serves `extract-worker`, each with its limits.
    Exe(PathBuf),
    /// In this process, without limits: only in the test build, so the shipped service cannot extract unlimited.
    #[cfg(any(test, feature = "test-knobs"))]
    InProcess,
    /// No limited worker can start (this program's path is unknown, why): nothing is extracted.
    Unknown(String),
}

pub struct EngineOpts {
    pub worker: Worker,
}

pub struct Engine {
    pub cfg: Context,
    pub store: Store,
    pub data: PathBuf,
    pub embedder: Option<Arc<dyn Embedder>>,
    pub embedder_error: Option<String>,
    current: RwLock<Option<Arc<Generation>>>,
    pub progress: Progress,
    pub pool: Pool,
    pub ws: WorkspaceStore,
    /// CX-3: what Georg did (usage log) and what follows from it.
    pub learn: crate::learn::Learn,
    /// DB4: the habits, the other half of the one local memory.
    pub habits: crate::habits::Habits,
    wake: (Mutex<bool>, Condvar),
    index_lock: Mutex<()>,
    /// The keyword index failed at the last search (said once until it answers again).
    keyword_failing: AtomicBool,
}

pub fn start_embedder(cfg: &Context, data: &Path) -> (Option<Arc<dyn Embedder>>, Option<String>) {
    match cfg.embedder.kind.as_str() {
        "fake" if crate::knobs::ON => (Some(Arc::new(crate::embed::fake::Fake::new(256))), None),
        // C1: the shipped build never ranks by the hashing stand-in.
        "fake" => (None, Some("embedder fake exists only in the test build; keyword search only".into())),
        "none" => (None, Some("embedder off (context.embedder.kind = none)".into())),
        _ => match crate::embed::llama::LlamaCpu::start(&cfg.embedder, data, cfg.index.background) {
            Ok(l) => (Some(Arc::new(l)), None),
            Err(e) => {
                crate::event!("warn", "embedder.fallback", from = "llama", to = "keyword_only", reason = e.clone());
                (None, Some(e))
            }
        },
    }
}

impl Engine {
    pub fn open(cfg: Context, data: &Path, opts: EngineOpts) -> Result<Engine, String> {
        let store = Store::open(data, true)?;
        crate::event::open_sink(data);
        let (embedder, embedder_error) = start_embedder(&cfg, data);
        let limits = Limits { max_text_bytes: (cfg.index.max_file_mb.max(1) << 20) as usize };
        let iso = match opts.worker {
            Worker::Exe(exe) => Isolation::Process { exe, mem_mb: cfg.index.extract_mem_mb },
            #[cfg(any(test, feature = "test-knobs"))]
            Worker::InProcess => Isolation::InProcess,
            Worker::Unknown(why) => Isolation::Unbound(format!("no worker program: {why}")),
        };
        let pool = Pool::new(iso, cfg.index.threads, Duration::from_secs(cfg.index.extract_seconds.max(1)), limits);
        let current = match Generation::load(&store, cfg.index.hnsw_min_chunks) {
            Ok(g) => g.map(Arc::new),
            Err(e) => {
                // A broken generation is derived data: rebuild instead of failing (DESIGN §4.1).
                crate::event!("warn", "recover.generation_broken", reason = e);
                None
            }
        };
        let ws = WorkspaceStore::open(&data.join("workspaces")).map_err(|e| format!("workspaces: {e}"))?;
        let learn = crate::learn::Learn::open(data);
        let habits = crate::habits::Habits::open(data);
        Ok(Engine {
            cfg,
            store,
            data: data.to_path_buf(),
            embedder,
            embedder_error,
            current: RwLock::new(current),
            progress: Progress::default(),
            pool,
            ws,
            learn,
            habits,
            wake: (Mutex::new(false), Condvar::new()),
            index_lock: Mutex::new(()),
            keyword_failing: AtomicBool::new(false),
        })
    }

    pub fn generation(&self) -> Option<Arc<Generation>> {
        // Poisoned only by a panic, which its message reported.
        self.current.read().ok().and_then(|g| g.clone())
    }

    /// The keyword index's hits; one that fails answers none (the search goes on with the vectors) and is said
    /// once until it answers again (decision for Georg, cleanup-survey.md: the list then looks empty).
    fn keyword_hits(&self, g: &Generation, query: &str, want: usize) -> Vec<(u32, f32)> {
        match g.kidx.search(query, want) {
            Ok(h) => {
                if self.keyword_failing.load(Ordering::Relaxed) {
                    self.keyword_failing.store(false, Ordering::Relaxed);
                }
                h
            }
            Err(e) => {
                if !self.keyword_failing.swap(true, Ordering::Relaxed) {
                    crate::event!("warn", "search.keyword_failed", error = e.to_string());
                }
                Vec::new()
            }
        }
    }

    /// One indexing run; swaps in the new generation when there is one.
    pub fn index_now(&self) -> Result<Outcome, String> {
        let _one = self.index_lock.lock().map_err(|_| "poisoned")?;
        let prev = self.generation();
        let ctx = indexer::Ctx {
            cfg: &self.cfg,
            store: &self.store,
            embedder: self.embedder.as_deref(),
            pool: &self.pool,
            progress: &self.progress,
        };
        let out = indexer::run_once(&ctx, prev.as_ref().map(|g| &g.cat))?;
        if out.generation.is_some() {
            let g = Generation::load(&self.store, self.cfg.index.hnsw_min_chunks)?.map(Arc::new);
            if let Ok(mut w) = self.current.write() {
                *w = g;
            }
        }
        Ok(out)
    }

    /// The query's vector when the model answers within 300 ms (the key of a dismissal).
    pub fn query_vec(&self, q: &str) -> Option<Vec<f32>> {
        let g = self.generation()?;
        let emb = self.embedder.as_ref().filter(|m| g.cat.embedder.as_deref() == Some(m.id()))?;
        // A model that does not answer in time gives no key: the dismissal then holds for the words alone.
        emb.embed(EmbedKind::Query, &[q], Duration::from_millis(300))
            .map_err(|e| crate::event!("info", "dismiss.no_query_vector", error = e.to_string()))
            .ok()?
            .pop()
    }

    /// Wake the indexer thread now (after a `reindex` request or `forget index`).
    pub fn wake_indexer(&self) {
        if let Ok(mut w) = self.wake.0.lock() {
            *w = true;
            self.wake.1.notify_all();
        }
    }

    /// The indexer loop of `ctxd serve`: run, then sleep until the rescan interval or a wake-up.
    pub fn indexer_loop(self: &Arc<Self>) {
        // The workers it starts inherit the class (prio.rs).
        if self.cfg.index.background && !crate::prio::background() {
            crate::event!("warn", "prio.refused", class = "background");
        }
        let rescan = self.cfg.index.rescan_seconds.max(1);
        // After the model failed mid-run: the vectors again in a minute, then less often (a dead model
        // would otherwise rebuild the keyword generation every minute).
        let mut retry = 0u64;
        loop {
            match self.index_now() {
                Ok(o) if o.embedder_failed => {
                    retry = if retry == 0 { EMBED_RETRY_SECONDS } else { retry * 2 };
                    crate::event!("warn", "index.vectors_later", seconds = retry.min(rescan));
                }
                Ok(_) => retry = 0,
                Err(e) => crate::event!("warn", "index.retry_later", reason = e),
            }
            // Poisoned only by a panic, which its message reported; the loop ends with it.
            let Ok(mut w) = self.wake.0.lock() else { return };
            let wait = Duration::from_secs(if retry > 0 { retry.min(rescan) } else { rescan });
            if !*w {
                w = match self.wake.1.wait_timeout(w, wait) {
                    Ok((g, _)) => g,
                    // Poisoned, as above.
                    Err(_) => return,
                };
            }
            *w = false;
        }
    }

    pub fn clear_generation(&self) {
        if let Ok(mut w) = self.current.write() {
            *w = None;
        }
    }

    pub fn doc_text(&self, g: &Generation, doc: u32) -> String {
        g.cat
            .docs
            .get(doc as usize)
            .and_then(|d| self.store.get_text(&d.hash, EXTRACTOR_VERSION))
            .map(|t| t.text)
            .unwrap_or_default()
    }

    fn allowed(&self, g: &Generation, req: &SearchReq, d: u32) -> bool {
        let Some(doc) = g.cat.docs.get(d as usize) else { return false };
        if req.caller == Caller::Mcp && doc.private {
            return false;
        }
        if req.hidden.contains(&doc.id) {
            return false;
        }
        if let Some(k) = &req.kinds
            && !k.iter().any(|k| *k == doc.kind || (k == "text" && doc.kind == "md"))
        {
            return false;
        }
        if let Some(rs) = &req.roots {
            let ok = doc.paths.iter().any(|p| {
                rs.iter().any(|r| {
                    g.cat
                        .roots
                        .get(p.root)
                        .is_some_and(|root| Path::new(&root.path) == Path::new(r) || Path::new(&root.path).ends_with(r))
                })
            });
            if !ok {
                return false;
            }
        }
        if let Some(since) = req.since
            && doc.mtime < since
        {
            return false;
        }
        true
    }

    /// The search of DESIGN §7.1. Returns every scored candidate that passed the gate, best first, cut to
    /// `limit` (with `force_doc`, that document is kept even below the gate, for `explain`).
    pub fn search(&self, req: &SearchReq) -> SearchOut {
        let t0 = Instant::now();
        let Some(g) = self.generation() else {
            return SearchOut { partial: Some("index_empty".into()), ..Default::default() };
        };
        let rc = &self.cfg.rank;
        let k = rc.candidates.max(req.limit.saturating_mul(5)).max(1);
        let allow = |d: u32| self.allowed(&g, req, d) || Some(d) == req.force_doc;
        let (qvec, partial) = self.query_vector(&g, req, t0);
        let mut c = self.candidates(&g, req, &qvec, k, &allow);
        let (mut scored, w, qkey) = self.score(&g, req, &qvec, &mut c);
        let mut cands = c.cands;
        let n_cands = cands.len();
        rank::sort(&mut scored);
        let mut hits: Vec<Hit> = Vec::with_capacity(req.limit.min(scored.len()));
        for (i, s) in scored.into_iter().enumerate() {
            if (i < req.limit || Some(s.doc) == req.force_doc)
                && let Some(h) = cands.remove(&s.doc)
            {
                hits.push(h);
            }
        }
        let took = t0.elapsed().as_millis() as u64;
        let m = &crate::event::METRICS;
        m.searches.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m.search_ms_total.fetch_add(took, std::sync::atomic::Ordering::Relaxed);
        if partial.is_some() {
            m.search_partial.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        crate::event!("info", "search", took_ms = took, results = hits.len(), partial = partial.is_some());
        SearchOut {
            hits,
            partial,
            took_ms: took,
            embedder: g.cat.embedder.clone(),
            weights: Some(w),
            candidates: n_cands,
            qkey: Some(qkey),
        }
    }

    /// The query's vector within the deadline; without it the second value says why the result is partial.
    fn query_vector(&self, g: &Generation, req: &SearchReq, t0: Instant) -> (Option<Vec<f32>>, Option<String>) {
        let mut partial = None;
        let qvec = match (&self.embedder, &g.vec) {
            (Some(emb), Some(_)) if g.cat.embedder.as_deref() == Some(emb.id()) => {
                let left = req.deadline.saturating_sub(t0.elapsed()).max(Duration::from_millis(1));
                match emb.embed(EmbedKind::Query, &[req.query.as_str()], left) {
                    Ok(mut v) => v.pop(),
                    Err(e) => {
                        partial = Some(match e {
                            crate::embed::EmbedError::Timeout => "embedder_slow".to_string(),
                            e => format!("embedder_unavailable: {e}"),
                        });
                        None
                    }
                }
            }
            (_, None) => {
                partial = Some("no_vectors_in_index".into());
                None
            }
            _ => {
                partial = Some("embedder_unavailable".into());
                None
            }
        };
        (qvec, partial)
    }

    /// The candidates: the top K documents of each list (chunks collapsed per document before the cut), the
    /// forced document, and the vector part of the keyword-only ones; with each list's ranks.
    fn candidates(&self, g: &Generation, req: &SearchReq, qvec: &Option<Vec<f32>>, k: usize, allow: &dyn Fn(u32) -> bool) -> Candidates {
        let calib = g.cat.calib;
        let rc = &self.cfg.rank;
        let mut cands: HashMap<u32, Hit> = HashMap::new();
        let new_hit = |doc| Hit {
            doc,
            parts: Parts::default(),
            s: 0.0,
            matching: 0,
            cos: None,
            bm25: 0.0,
            v_chunk: None,
            b_chunk: None,
            gate: false,
            co: Default::default(),
            d: 0.0,
        };
        let match_cos = calib.floor + rc.v_min * (calib.ceil - calib.floor);
        let mut v_rank: HashMap<u32, usize> = HashMap::new();
        if let (Some(q), Some(vi)) = (&qvec, &g.vec) {
            for (i, h) in vi.top_docs(q, k, match_cos, allow).into_iter().enumerate() {
                let e = cands.entry(h.doc).or_insert_with(|| new_hit(h.doc));
                e.cos = Some(h.cos);
                e.v_chunk = Some(h.chunk);
                e.matching = e.matching.max(h.matching);
                v_rank.insert(h.doc, i);
            }
        }
        let mut b_rank: HashMap<u32, usize> = HashMap::new();
        let mut want = k * 4;
        loop {
            let hits = self.keyword_hits(g, &req.query, want);
            let mut per: HashMap<u32, (f32, u32, u32)> = HashMap::new();
            for (c, s) in &hits {
                let Some(&(d, _, _)) = g.chunks.get(*c as usize) else { continue };
                if !allow(d) {
                    continue;
                }
                let e = per.entry(d).or_insert((f32::MIN, *c, 0));
                if *s > e.0 {
                    e.0 = *s;
                    e.1 = *c;
                }
                e.2 += 1;
            }
            if per.len() >= k || hits.len() < want {
                let mut list: Vec<(u32, (f32, u32, u32))> = per.into_iter().collect();
                list.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(&b.0)));
                list.truncate(k);
                for (i, (d, (s, c, n))) in list.into_iter().enumerate() {
                    let e = cands.entry(d).or_insert_with(|| new_hit(d));
                    e.bm25 = s;
                    e.b_chunk = Some(c);
                    e.matching = e.matching.max(n);
                    b_rank.insert(d, i);
                }
                break;
            }
            want *= 2;
        }
        if let Some(fd) = req.force_doc {
            cands.entry(fd).or_insert_with(|| new_hit(fd));
        }
        // Keyword-only candidates still get their V (one document's chunks, cheap).
        if let (Some(q), Some(vi)) = (&qvec, &g.vec) {
            for h in cands.values_mut().filter(|h| h.cos.is_none()) {
                if let Some(d) = g.cat.docs.get(h.doc as usize)
                    && let Some((cos, c)) = vi.doc_best(q, d.chunk_start as usize, d.chunk_count as usize)
                {
                    h.cos = Some(cos);
                    h.v_chunk = Some(c);
                }
            }
        }
        Candidates { cands, v_rank, b_rank }
    }

    /// Every candidate scored (CX-3's anchors for C); those past the gate (and the forced one) as `Scored`,
    /// with the weights used and the query's key.
    fn score(&self, g: &Generation, req: &SearchReq, qvec: &Option<Vec<f32>>, c: &mut Candidates) -> (Vec<Scored>, rank::Weights, crate::learn::QKey) {
        let rc = &self.cfg.rank;
        let calib = g.cat.calib;
        let (cands, v_rank, b_rank) = (&mut c.cands, &c.v_rank, &c.b_rank);
        let max_b = cands.values().map(|h| h.bm25).fold(0.0f32, f32::max);
        // CX-3: the anchors of C (the workspace's documents, else those opened after similar queries).
        let qkey = self.learn.qkey(&req.query, qvec.as_deref());
        let mut anchors: Vec<(String, f64)> =
            if req.anchors.is_empty() { self.learn.anchors(&qkey) } else { req.anchors.iter().map(|a| (a.clone(), 1.0)).collect() };
        // A private document must not even steer what Claude sees: co-use with it would leak its title
        // through "why"/explain and its existence through the ranking.
        if req.caller == Caller::Mcp {
            anchors.retain(|(a, _)| g.by_id.get(a).is_some_and(|&j| !g.cat.docs[j as usize].private));
        }
        let has_c = !anchors.is_empty();
        let w = rank::weights(rc, qvec.is_some(), has_c);
        let now = self.learn.now();
        let mut scored = Vec::with_capacity(cands.len());
        for h in cands.values_mut() {
            let d = &g.cat.docs[h.doc as usize];
            let seen = self.learn.last_open(&d.id).unwrap_or(0).max(d.mtime);
            let age_days = (now - seen) as f32 / 86_400.0;
            h.co = if has_c { self.learn.co_use(&d.id, &anchors) } else { Default::default() };
            h.d = self.learn.dismissed(&d.id, &qkey);
            h.parts = Parts {
                v: if qvec.is_some() { h.cos.map(|c| rank::calibrated(c, calib.floor, calib.ceil)) } else { None },
                b: if max_b > 0.0 { h.bm25 / max_b } else { 0.0 },
                c: has_c.then(|| 1.0 - (-h.co.a / rc.tau.max(1e-3)).exp()),
                r: rank::recency(age_days, rc.t_half_days),
                x: 1.0 - (-h.d / 2.0).exp(),
            };
            h.gate = rank::passes_gate(&h.parts, rc);
            h.s = if rc.fusion == "rrf" {
                rank::rrf(v_rank.get(&h.doc).copied(), b_rank.get(&h.doc).copied()) * 30.0 + w.r * h.parts.r * 0.01
            } else {
                rank::score(&h.parts, &w)
            };
            if h.gate || Some(h.doc) == req.force_doc {
                scored.push(Scored { doc: h.doc, s: h.s, matching: h.matching, r: h.parts.r });
            }
        }
        (scored, w, qkey)
    }
}
