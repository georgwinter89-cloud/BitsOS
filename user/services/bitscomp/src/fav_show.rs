//! What the favourites bar shows of a favourite (Georg 27.11.): a program (`programm/<id>`) by its icon and name
//! from the library's index (the name the room gives it, `library::name_in`: the file view is "Dateien" in a BitsOS
//! room), an id the library does not know as that id plainly; any other address as itself.

use crate::library::{Icon, Index};
use crate::room::RoomKind;

#[derive(Clone, Debug, PartialEq)]
pub struct FavShow {
    pub label: String,
    /// The program's icon, None for an address that names no known program.
    pub icon: Option<Icon>,
}

pub fn fav_show(ix: &Index, addr: &str, room: RoomKind) -> FavShow {
    let a = crate::address::normalise(addr);
    let Some(id) = a.strip_prefix("programm/") else { return FavShow { label: addr.to_string(), icon: None } };
    match crate::library_view::entry_of(ix, &a) {
        Some(e) => FavShow { label: crate::library::name_in(e, room), icon: Some(e.icon.clone()) },
        None => FavShow { label: id.to_string(), icon: None },
    }
}

impl crate::state::App {
    /// The favourites bar's items, one per favourite in its order.
    pub fn fav_shows(&self) -> Vec<FavShow> {
        self.desk.favourites.iter().map(|a| fav_show(&self.library, a, self.room())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Index;

    /// The favourites bar shows a known program by the library's icon and name, an unknown id plainly, any other address as itself.
    #[test]
    fn a_program_shows_its_icon_and_name_and_other_addresses_stay_text() {
        let ix = Index::builtin();
        let t = fav_show(&ix, "programm/terminal", RoomKind::BitsOs);
        let e = ix.by_address("programm/terminal").unwrap();
        assert_eq!(t, FavShow { label: e.name.clone(), icon: Some(e.icon.clone()) }, "the library's name and icon");
        assert_eq!(fav_show(&ix, " App/Terminal ", RoomKind::BitsOs).label, e.name, "written another way, the same program");
        let none = fav_show(&ix, "programm/libreoffice-writer", RoomKind::BitsOs);
        assert_eq!(none, FavShow { label: "libreoffice-writer".into(), icon: None }, "an id the library does not know: plainly, not capitalised");
        for a in ["einstellungen/aussehen", "einstellungen", "https://example.org", "dokumente/x"] {
            assert_eq!(fav_show(&ix, a, RoomKind::BitsOs), FavShow { label: a.into(), icon: None }, "no program: as today");
        }
    }

    /// The bar draws a program's icon (here its fallback square, as while its picture is still read) before its
    /// name, and an address alone as text
    #[test]
    fn the_bar_draws_the_icon_before_the_name() {
        use crate::chrome::{FAV_ICON, FAV_PAD, FavItem, Inputs, layout};
        use crate::layout::Rect;
        let t = crate::theme::Theme::default();
        let items = vec![
            FavShow { label: "Discord".into(), icon: Some(Icon::Pending("/x/discord.png".into())) },
            FavShow { label: "einstellungen/aussehen".into(), icon: None },
        ];
        let favourites = items.iter().map(|f| FavItem { label: f.label.clone(), icon: f.icon.is_some() }).collect();
        let chrome = layout(&t, &Inputs { size: (2048, 1152), favourites, workspaces: 1, minimized: 0, reveal: None, tv: None });
        let c = crate::chrome_draw::favs(&crate::chrome_draw::FavLook { chrome: chrome.clone(), theme: 0, items, hover: None }, &t);
        let bar = chrome.favs.unwrap();
        let at = |r: Rect| (((r.x - bar.x) as f64 * t.scale) as i32, ((r.y - bar.y) as f64 * t.scale) as i32);
        let (a, b) = (chrome.fav_items[0], chrome.fav_items[1]);
        let corner = at(Rect { x: a.x + FAV_PAD + FAV_ICON / 2, y: a.y + a.h / 2 - FAV_ICON / 2 + 2, w: 1, h: 1 });
        assert_eq!(c.pixel(corner.0, corner.1), crate::canvas::pack(t.accent), "the fallback square in the accent");
        let left = at(Rect { x: b.x + FAV_PAD + FAV_ICON / 2, y: b.y + b.h / 2 - FAV_ICON / 2 + 2, w: 1, h: 1 });
        assert_ne!(c.pixel(left.0, left.1), crate::canvas::pack(t.accent), "no square before a plain address");
    }

    /// Wave 61 integration (BL's request): the pinned file view is named as its room's look names it.
    #[test]
    fn the_pinned_file_view_has_its_rooms_name() {
        let ix = Index::builtin();
        let a = format!("programm/{}", crate::library::EXPLORER_ID);
        assert_eq!(fav_show(&ix, &a, RoomKind::BitsOs).label, "Dateien");
        assert_eq!(fav_show(&ix, &a, RoomKind::Windows).label, "Datei-Explorer");
    }

    /// A favourite that names a program by its window word (wm_class) is found as the library finds it.
    #[test]
    fn a_program_named_by_its_window_word_is_that_program() {
        let mut ix = Index::builtin();
        let mut w = ix.entries.iter().find(|e| e.id == "terminal").unwrap().clone();
        (w.id, w.name, w.address, w.wm_class) = ("writer".into(), "Writer".into(), "programm/writer".into(), "libreoffice-writer".into());
        w.icon = Icon::Fallback('W');
        ix.entries.push(w);
        let s = fav_show(&ix, "programm/libreoffice-writer", RoomKind::BitsOs);
        assert_eq!(s, FavShow { label: "Writer".into(), icon: Some(Icon::Fallback('W')) }, "found as the library finds it");
    }
}
