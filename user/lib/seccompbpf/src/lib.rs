//! What the seccomp programs of bitsmcp, bitsinstall and ctxd's extract worker share (classic BPF,
//! linux-7.3.1/kernel/seccomp.c's rules, SX-1 on V2): the instruction, the start of every program (another arch or
//! an x32 number ends the process, `clone` only for threads, `clone3` ENOSYS so libc falls back to clone), the
//! lines that answer a list of calls or a call by one of its arguments, and an interpreter of exactly these
//! instructions for the services' tests. Each service keeps its own lists.
#![forbid(unsafe_code)]

/// One classic BPF instruction (`struct sock_filter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const JSET_K: u16 = 0x45;
const RET_K: u16 = 0x06;

pub const RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const RET_ERRNO: u32 = 0x0005_0000;
pub const RET_ALLOW: u32 = 0x7fff_0000;
pub const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const X32_BIT: u32 = 0x4000_0000;
const CLONE_THREAD: u32 = 0x0001_0000;
pub const ENOSYS: u32 = 38;

/// `struct seccomp_data` offsets.
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const OFF_ARG0: u32 = 16;

/// The low 32 bits of argument `n` (0..6) in `struct seccomp_data` (little endian).
fn off_arg(n: usize) -> u32 {
    OFF_ARG0 + 8 * n as u32
}

pub const NR_CLONE: u32 = 56;
pub const NR_CLONE3: u32 = 435;

fn ld(off: u32) -> Insn {
    Insn { code: LD_W_ABS, jt: 0, jf: 0, k: off }
}
pub fn ret(k: u32) -> Insn {
    Insn { code: RET_K, jt: 0, jf: 0, k }
}
fn jeq(k: u32, jt: u8, jf: u8) -> Insn {
    Insn { code: JEQ_K, jt, jf, k }
}

/// The start of both programs; after it the accumulator holds the call's number.
pub fn start() -> Vec<Insn> {
    vec![
        ld(OFF_ARCH),
        jeq(AUDIT_ARCH_X86_64, 1, 0),
        ret(RET_KILL_PROCESS),
        ld(OFF_NR),
        Insn { code: JGE_K, jt: 0, jf: 1, k: X32_BIT },
        ret(RET_KILL_PROCESS),
        // clone: threads only (A is the number again on the path that does not return).
        jeq(NR_CLONE, 0, 4),
        ld(OFF_ARG0),
        Insn { code: JSET_K, jt: 0, jf: 1, k: CLONE_THREAD },
        ret(RET_ALLOW),
        ret(RET_KILL_PROCESS),
        jeq(NR_CLONE3, 0, 1),
        ret(RET_ERRNO | ENOSYS),
    ]
}

/// Answers each call of `nrs` with `verdict`.
pub fn answer(p: &mut Vec<Insn>, nrs: &[u32], verdict: u32) {
    for &nr in nrs {
        p.push(jeq(nr, 0, 1));
        p.push(ret(verdict));
    }
}

/// Answers call `nr` by argument `arg` (its low 32 bits): `set` when it has a bit of `mask`, else `clear`.
pub fn answer_by_flags(p: &mut Vec<Insn>, nr: u32, arg: usize, mask: u32, set: u32, clear: u32) {
    p.push(jeq(nr, 0, 4));
    p.push(ld(off_arg(arg)));
    p.push(Insn { code: JSET_K, jt: 0, jf: 1, k: mask });
    p.push(ret(set));
    p.push(ret(clear));
}

/// Answers call `nr` by argument `arg` (its low 32 bits): `matched` when it is one of `values`, else `other`.
pub fn answer_by_value(p: &mut Vec<Insn>, nr: u32, arg: usize, values: &[u32], matched: u32, other: u32) {
    p.push(jeq(nr, 0, (2 + 2 * values.len()) as u8));
    p.push(ld(off_arg(arg)));
    for &v in values {
        p.push(jeq(v, 0, 1));
        p.push(ret(matched));
    }
    p.push(ret(other));
}

/// The program's verdict for a call (an interpreter of exactly the instructions above), for the services' tests.
pub fn verdict(p: &[Insn], arch: u32, nr: u32, arg0: u64) -> u32 {
    verdict_args(p, arch, nr, [arg0, 0, 0, 0, 0, 0])
}

/// `verdict` with all six arguments.
pub fn verdict_args(p: &[Insn], arch: u32, nr: u32, args: [u64; 6]) -> u32 {
    let mut a: u32 = 0;
    let mut pc = 0usize;
    while pc < p.len() {
        let i = p[pc];
        match i.code {
            LD_W_ABS => {
                a = match i.k {
                    OFF_NR => nr,
                    OFF_ARCH => arch,
                    k if k >= OFF_ARG0 && k < off_arg(6) && (k - OFF_ARG0) % 8 == 0 => args[((k - OFF_ARG0) / 8) as usize] as u32,
                    _ => 0,
                }
            }
            RET_K => return i.k,
            JEQ_K | JGE_K | JSET_K => {
                let t = match i.code {
                    JEQ_K => a == i.k,
                    JGE_K => a >= i.k,
                    _ => a & i.k != 0,
                };
                pc += if t { i.jt as usize } else { i.jf as usize };
            }
            _ => return RET_KILL_PROCESS,
        }
        pc += 1;
    }
    RET_KILL_PROCESS
}

/// True if every jump of `p` lands inside it (the kernel's checker refuses the program otherwise).
pub fn jumps_inside(p: &[Insn]) -> bool {
    p.iter().enumerate().all(|(i, ins)| ins.code == RET_K || ins.code == LD_W_ABS || i + 1 + ins.jt.max(ins.jf) as usize <= p.len() - 1)
}
