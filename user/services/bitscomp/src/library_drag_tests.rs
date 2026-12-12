use super::*;
use crate::chrome::{FavItem, Inputs, layout};
use crate::settings::Values;

fn chrome(favourites: &[&str], bar: bool) -> Chrome {
    let mut v = Values::default();
    v.set("theme.layout.favourites_bar", if bar { "true" } else { "false" });
    let t = crate::theme::Theme::build(&v);
    let favourites = favourites.iter().map(|l| FavItem { label: l.to_string(), icon: true }).collect();
    layout(&t, &Inputs { size: (2048, 1152), favourites, workspaces: 1, minimized: 0, reveal: None, tv: None })
}

/// A tile dropped on the bar lands before the first item whose middle lies right of the pointer
#[test]
fn the_drop_place_is_counted_by_the_items_middles() {
    let r = |x: i32| Rect { x, y: 0, w: 100, h: 26 };
    let items = [r(0), r(106), r(212)];
    assert_eq!(drop_index(&items, -5.0), 0);
    assert_eq!(drop_index(&items, 49.0), 0, "left half of the first: before it");
    assert_eq!(drop_index(&items, 51.0), 1, "right half of the first: after it");
    assert_eq!(drop_index(&items, 200.0), 2);
    assert_eq!(drop_index(&items, 900.0), 3, "past the last: at the end");
    assert_eq!(drop_index(&[], 10.0), 0);
}

/// Over the bar the drop has a place and a marker in the gap it lands in; off the bar, or without one, none
#[test]
fn the_bar_shows_where_a_dropped_tile_lands() {
    let c = chrome(&["Terminal", "Discord", "Brave"], true);
    let bar = c.favs.unwrap();
    let (a, b) = (c.fav_items[0], c.fav_items[1]);
    let y = (bar.y + bar.h / 2) as f64;
    let (i, x) = drop_at(&c, (a.x + a.w - 2) as f64, y).unwrap();
    assert_eq!(i, 1);
    assert!(x > a.x + a.w && x < b.x, "the marker sits in the gap between the first two: {x}");
    let (i, x) = drop_at(&c, (a.x + 2) as f64, y).unwrap();
    assert_eq!((i, x), (0, a.x - FAV_GAP / 2), "before the first");
    let last = *c.fav_items.last().unwrap();
    assert_eq!(drop_at(&c, (bar.x + bar.w - 20) as f64, y), Some((3, last.x + last.w + FAV_GAP / 2)), "after the last");
    assert_eq!(drop_at(&c, (a.x + 2) as f64, (bar.y + bar.h + 5) as f64), None, "below the bar: no place");
    assert_eq!(drop_at(&c, (a.x + 2) as f64, (bar.y - 5) as f64), None, "in the top bar: no place");
    let empty = chrome(&[], true);
    let eb = empty.favs.unwrap();
    assert_eq!(drop_at(&empty, 600.0, (eb.y + 3) as f64), Some((0, empty.work.x + 16)), "an empty bar: where its first item begins");
    let none = chrome(&["Terminal"], false);
    assert!(none.favs.is_none());
    assert_eq!(drop_at(&none, (a.x + 2) as f64, y), None, "without the bar a drop pins nothing");
}
