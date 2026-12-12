//! The one writer of the JSON lines the register and the result records are made of (`abi_diff`'s `Json` reads
//! them back). A field whose value is `None` is left out.
use crate::abi_diff::jstr;

/// A JSON object built field by field.
#[derive(Default)]
pub struct Obj(Vec<String>);

impl Obj {
    pub fn s(mut self, k: &str, v: Option<&str>) -> Obj {
        if let Some(v) = v {
            self.0.push(format!("{}:{}", jstr(k), jstr(v)));
        }
        self
    }

    /// A number, rounded to thousandths; one that is not finite is left out (JSON has none).
    pub fn n(mut self, k: &str, v: Option<f64>) -> Obj {
        if let Some(v) = v.filter(|v| v.is_finite()) {
            self.0.push(format!("{}:{}", jstr(k), (v * 1000.0).round() / 1000.0));
        }
        self
    }

    pub fn b(mut self, k: &str, v: bool) -> Obj {
        self.0.push(format!("{}:{v}", jstr(k)));
        self
    }

    /// An array of strings (written when empty too).
    pub fn list<'a>(mut self, k: &str, v: impl IntoIterator<Item = &'a str>) -> Obj {
        let items: Vec<String> = v.into_iter().map(jstr).collect();
        self.0.push(format!("{}:[{}]", jstr(k), items.join(",")));
        self
    }

    /// A value that is JSON already.
    pub fn raw(mut self, k: &str, v: Option<String>) -> Obj {
        if let Some(v) = v {
            self.0.push(format!("{}:{v}", jstr(k)));
        }
        self
    }

    pub fn line(self) -> String {
        format!("{{{}}}\n", self.0.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_diff::Json;

    /// Every kind of field reads back; a `None` field and a number JSON cannot hold are left out.
    #[test]
    fn every_field_reads_back() {
        let l = Obj::default()
            .s("id", Some("a \"q\" \\ b"))
            .s("none", None)
            .n("secs", Some(1.23456))
            .n("nan", Some(f64::NAN))
            .b("judges_time", true)
            .list("runs", ["gate", "fullrun"])
            .list("problems", [])
            .raw("load", Some("[1,2,3]".into()))
            .line();
        assert!(l.ends_with("}\n"));
        let j = Json::parse(l.trim_end()).unwrap();
        assert_eq!(j.get("id").and_then(Json::as_str), Some("a \"q\" \\ b"));
        assert_eq!((j.get("none"), j.get("nan")), (None, None));
        assert_eq!(j.get("secs"), Some(&Json::Num(1.235)));
        assert_eq!(j.get("judges_time"), Some(&Json::Bool(true)));
        assert!(matches!(j.get("runs"), Some(Json::Arr(v)) if v.len() == 2));
        assert!(matches!(j.get("problems"), Some(Json::Arr(v)) if v.is_empty()));
        assert!(matches!(j.get("load"), Some(Json::Arr(v)) if v.len() == 3));
    }
}
