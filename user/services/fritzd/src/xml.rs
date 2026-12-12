//! The XML of TR-064 (plan/spec/tv-block.md 4.2): the SOAP request built from fixed text, and what fritzd reads
//! from the box's answers with quick-xml: an action's out arguments, a fault's UPnP error, the services of
//! tr64desc.xml and the host list file. Names are compared without their namespace prefix (the box writes `u:`,
//! `s:` and none, depending on the file).

use quick_xml::Reader;
use quick_xml::events::Event;

/// One step of the walk: an element opens (its path of local names), or a leaf element ends with its text.
enum Ev<'a> {
    Open(&'a [String]),
    Leaf(&'a [String], String),
}

/// Walks `xml` once; text is unescaped (entities and character references) and trimmed.
fn walk(xml: &str, mut f: impl FnMut(Ev)) -> Result<(), String> {
    let mut r = Reader::from_str(xml);
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut leaf = true;
    loop {
        match r.read_event().map_err(|e| format!("XML at byte {}: {e}", r.buffer_position()))? {
            Event::Start(e) => {
                path.push(AsRef::<str>::as_ref(&e.local_name()).to_string());
                f(Ev::Open(&path));
                text.clear();
                leaf = true;
            }
            Event::Empty(e) => {
                path.push(AsRef::<str>::as_ref(&e.local_name()).to_string());
                f(Ev::Open(&path));
                f(Ev::Leaf(&path, String::new()));
                path.pop();
                leaf = false;
            }
            Event::Text(t) => text.push_str(t.as_ref()),
            Event::CData(c) => text.push_str(c.as_ref()),
            Event::GeneralRef(g) => {
                let raw: &str = &g;
                let one = format!("&{raw};");
                text.push_str(&quick_xml::escape::unescape(&one).map_err(|e| format!("XML entity {one}: {e}"))?);
            }
            Event::End(_) => {
                if leaf {
                    f(Ev::Leaf(&path, text.trim().to_string()));
                }
                path.pop();
                text.clear();
                leaf = false;
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// Text for an element's content: `&`, `<`, `>` and quotes escaped (a MAC or an address never holds them, a
/// value that did would not end the element).
fn esc(s: &str) -> String {
    quick_xml::escape::escape(s).into_owned()
}

/// The SOAP request for `action` of `service` with its in arguments in their order.
pub fn envelope(service: &str, action: &str, args: &[(&str, &str)]) -> String {
    let mut a = String::new();
    for (k, v) in args {
        a.push_str(&format!("<{k}>{}</{k}>", esc(v)));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\">{a}</u:{action}></s:Body></s:Envelope>"
    )
}

/// The out arguments of `<…:{action}Response>`, in their order. Err when the answer has no such element.
pub fn response(xml: &str, action: &str) -> Result<Vec<(String, String)>, String> {
    let want = format!("{action}Response");
    let mut out = Vec::new();
    let mut found = false;
    walk(xml, |ev| match ev {
        Ev::Open(p) if p.last() == Some(&want) => found = true,
        Ev::Leaf(p, t) if p.len() >= 2 && p[p.len() - 2] == want => out.push((p[p.len() - 1].clone(), t)),
        _ => {}
    })?;
    if !found {
        return Err(format!("the answer has no {want}"));
    }
    Ok(out)
}

/// A SOAP fault's UPnP error (code, description), if the answer is one.
pub fn fault(xml: &str) -> Option<(u32, String)> {
    let mut code = None;
    let mut text = String::new();
    // A fault that is no valid XML is no fault this reads: the caller reports the HTTP status.
    walk(xml, |ev| match ev {
        Ev::Leaf(p, t) if p.last().is_some_and(|n| n == "errorCode") => code = t.parse().ok(),
        Ev::Leaf(p, t) if p.last().is_some_and(|n| n == "errorDescription") => text = t,
        _ => {}
    })
    .ok()?;
    code.map(|c| (c, text))
}

/// The services of tr64desc.xml as (serviceType, controlURL).
pub fn services(xml: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    walk(xml, |ev| match ev {
        Ev::Open(p) if p.last().is_some_and(|n| n == "service") => out.push((String::new(), String::new())),
        Ev::Leaf(p, t) if p.len() >= 2 && p[p.len() - 2] == "service" => {
            if let Some(last) = out.last_mut() {
                match p[p.len() - 1].as_str() {
                    "serviceType" => last.0 = t,
                    "controlURL" => last.1 = t,
                    _ => {}
                }
            }
        }
        _ => {}
    })?;
    out.retain(|(t, u)| !t.is_empty() && u.starts_with('/'));
    Ok(out)
}

/// One device of the box's host list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    pub mac: String,
    pub ip: Option<String>,
    pub online: bool,
}

/// The host list file (`X_AVM-DE_GetHostListPath`): `<List><Item>` with MACAddress, IPAddress, HostName,
/// Active. Items without a MAC (the box's own entries) are left out.
pub fn hosts(xml: &str) -> Result<Vec<Host>, String> {
    let mut out: Vec<Host> = Vec::new();
    walk(xml, |ev| match ev {
        Ev::Open(p) if p.last().is_some_and(|n| n == "Item") => {
            out.push(Host { name: String::new(), mac: String::new(), ip: None, online: false })
        }
        Ev::Leaf(p, t) if p.len() >= 2 && p[p.len() - 2] == "Item" => {
            if let Some(h) = out.last_mut() {
                match p[p.len() - 1].as_str() {
                    "HostName" => h.name = t,
                    "MACAddress" => h.mac = t.to_ascii_uppercase(),
                    "IPAddress" => h.ip = Some(t).filter(|s| !s.is_empty()),
                    "Active" => h.online = t == "1",
                    _ => {}
                }
            }
        }
        _ => {}
    })?;
    out.retain(|h| !h.mac.is_empty());
    Ok(out)
}

/// Whether the rights of `X_AVM-DE_GetCurrentUser` (`<rights><path>BoxAdmin</path><access>readwrite</access>…`)
/// let the user change the box's settings.
pub fn may_change(rights: &str) -> Result<bool, String> {
    let mut last_path = String::new();
    let mut may = false;
    walk(rights, |ev| match ev {
        Ev::Leaf(p, t) if p.last().is_some_and(|n| n == "path") => last_path = t,
        Ev::Leaf(p, t) if p.last().is_some_and(|n| n == "access") => may |= last_path == "BoxAdmin" && t == "readwrite",
        _ => {}
    })?;
    Ok(may)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request carries the action in the service's namespace and its arguments escaped; the answer's out
    /// arguments are read whatever the prefixes; a fault gives its UPnP code.
    #[test]
    fn a_request_and_its_answer_and_a_fault() {
        let e = envelope("urn:dslforum-org:service:Hosts:1", "GetSpecificHostEntry", &[("NewMACAddress", "A<&>")]);
        assert!(e.contains("<u:GetSpecificHostEntry xmlns:u=\"urn:dslforum-org:service:Hosts:1\"><NewMACAddress>A&lt;&amp;&gt;</NewMACAddress></u:GetSpecificHostEntry>"), "{e}");
        let a = "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"x\"><s:Body><u:GetWANAccessByIPResponse xmlns:u=\"y\"><NewDisallow>1</NewDisallow><NewWANAccess>denied</NewWANAccess></u:GetWANAccessByIPResponse></s:Body></s:Envelope>";
        assert_eq!(
            response(a, "GetWANAccessByIP").unwrap(),
            vec![("NewDisallow".into(), "1".into()), ("NewWANAccess".into(), "denied".into())]
        );
        assert!(response(a, "GetInfo").unwrap_err().contains("GetInfoResponse"));
        let f = "<s:Envelope><s:Body><s:Fault><faultcode>s:Client</faultcode><detail><UPnPError xmlns=\"urn:dslforum-org:control-1-0\"><errorCode>714</errorCode><errorDescription>NoSuchEntryInArray</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>";
        assert_eq!(fault(f), Some((714, "NoSuchEntryInArray".into())));
        assert_eq!(fault(a), None);
    }

    /// The services of a description, nested in devices as the box writes them; the host list with its
    /// entities; the rights.
    #[test]
    fn the_description_the_host_list_and_the_rights() {
        let d = "<root><device><serviceList><service><serviceType>urn:dslforum-org:service:DeviceInfo:1</serviceType><controlURL>/upnp/control/deviceinfo</controlURL></service></serviceList><deviceList><device><serviceList><service><serviceType>urn:dslforum-org:service:Hosts:1</serviceType><controlURL>/upnp/control/hosts</controlURL></service></serviceList></device></deviceList></device></root>";
        assert_eq!(
            services(d).unwrap(),
            vec![
                ("urn:dslforum-org:service:DeviceInfo:1".into(), "/upnp/control/deviceinfo".into()),
                ("urn:dslforum-org:service:Hosts:1".into(), "/upnp/control/hosts".into())
            ]
        );
        let l = "<List><Item><Index>1</Index><IPAddress>192.168.100.30</IPAddress><MACAddress>aa:bb:cc:00:11:22</MACAddress><Active>1</Active><HostName>Fernseher &amp; Co</HostName></Item><Item><IPAddress></IPAddress><MACAddress>AA:BB:CC:00:11:33</MACAddress><Active>0</Active><HostName>Alt</HostName></Item><Item><MACAddress></MACAddress></Item></List>";
        let h = hosts(l).unwrap();
        assert_eq!(
            h[0],
            Host {
                name: "Fernseher & Co".into(),
                mac: "AA:BB:CC:00:11:22".into(),
                ip: Some("192.168.100.30".into()),
                online: true
            }
        );
        assert_eq!(h[1], Host { name: "Alt".into(), mac: "AA:BB:CC:00:11:33".into(), ip: None, online: false });
        assert_eq!(h.len(), 2);
        assert!(may_change("<rights><path>BoxAdmin</path><access>readwrite</access><path>Phone</path><access>none</access></rights>").unwrap());
        assert!(!may_change("<rights><path>BoxAdmin</path><access>read</access><path>Phone</path><access>readwrite</access></rights>").unwrap());
        assert!(services("<a></b>").is_err());
    }
}
