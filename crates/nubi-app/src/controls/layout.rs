//! Controls grid: tile catalog, dense first-fit packing and the edit-mode operations.
//! Ported from `docs/mockups/controls-tab.html` (CSS grid, 8 columns, `row dense`).
use serde::{Deserialize, Serialize};

/// Grid columns a layout is saved in. The open notch wraps the ones in use.
pub const COLS: u8 = 8;
/// Columns shown on a side edge.
const FOLD: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Size {
    #[serde(rename = "1x1")]
    S11,
    #[serde(rename = "2x1")]
    S21,
    #[serde(rename = "3x1")]
    S31,
    #[serde(rename = "1x2")]
    S12,
    #[serde(rename = "2x2")]
    S22,
    #[serde(rename = "4x1")]
    S41,
    #[serde(rename = "4x2")]
    S42,
}

impl Size {
    /// Width and height in cells.
    pub fn dims(self) -> (u8, u8) {
        match self {
            Size::S11 => (1, 1),
            Size::S21 => (2, 1),
            Size::S31 => (3, 1),
            Size::S12 => (1, 2),
            Size::S22 => (2, 2),
            Size::S41 => (4, 1),
            Size::S42 => (4, 2),
        }
    }
}

pub struct Tile {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub section: &'static str,
    /// Allowed sizes; the first is the default.
    pub sizes: &'static [Size],
    /// A single on/off (or one-tap action) tile.
    pub toggle: bool,
}

use Size::*;
pub const CATALOG: &[Tile] = &[
    Tile { id: "wifi", name: "Wi-Fi", icon: "wifi", section: "Connectivity", sizes: &[S11, S21, S31], toggle: true },
    Tile { id: "bt", name: "Bluetooth", icon: "bt", section: "Connectivity", sizes: &[S11, S21, S31], toggle: true },
    Tile { id: "air", name: "Airplane mode", icon: "air", section: "Connectivity", sizes: &[S11, S21], toggle: true },
    Tile { id: "hot", name: "Hotspot", icon: "hot", section: "Connectivity", sizes: &[S11, S21], toggle: true },
    Tile { id: "bri", name: "Brightness", icon: "sun", section: "Display", sizes: &[S12, S22, S21, S41, S11], toggle: false },
    Tile { id: "vol", name: "Volume", icon: "vol", section: "Sound", sizes: &[S12, S22, S21, S41, S11], toggle: false },
    Tile { id: "focus", name: "Do not disturb", icon: "focus", section: "Focus", sizes: &[S21, S11], toggle: true },
    Tile { id: "night", name: "Night light", icon: "night", section: "Display", sizes: &[S11, S21], toggle: true },
    Tile { id: "saver", name: "Energy saver", icon: "saver", section: "Power", sizes: &[S11, S21], toggle: true },
    Tile { id: "project", name: "Second screen", icon: "project", section: "Display", sizes: &[S11, S21], toggle: true },
    Tile { id: "share", name: "Nearby sharing", icon: "share", section: "Connectivity", sizes: &[S11, S21], toggle: true },
    Tile { id: "settings", name: "Settings", icon: "gear", section: "Windows", sizes: &[S11, S21], toggle: true },
    // One-tap actions.
    Tile { id: "lock", name: "Lock PC", icon: "lock", section: "Windows", sizes: &[S11, S21], toggle: true },
    Tile { id: "sleep", name: "Sleep PC", icon: "sleep", section: "Windows", sizes: &[S11, S21], toggle: true },
    Tile { id: "shot", name: "Screenshot", icon: "shot", section: "Capture", sizes: &[S11, S21], toggle: true },
    Tile { id: "record", name: "Record screen", icon: "record", section: "Capture", sizes: &[S11, S21], toggle: true },
    Tile { id: "camera", name: "Camera", icon: "camera", section: "Capture", sizes: &[S11, S21], toggle: true },
    Tile { id: "calc", name: "Calculator", icon: "calc", section: "Apps", sizes: &[S11, S21], toggle: true },
    Tile { id: "timer", name: "Timer", icon: "timer", section: "Apps", sizes: &[S11, S21], toggle: true },
    Tile { id: "clip", name: "Clipboard", icon: "clip", section: "Apps", sizes: &[S11, S21], toggle: true },
    Tile { id: "emoji", name: "Emoji", icon: "emoji", section: "Apps", sizes: &[S11, S21], toggle: true },
    Tile { id: "captions", name: "Live captions", icon: "captions", section: "Accessibility", sizes: &[S11, S21], toggle: true },
    // System on/off settings.
    Tile { id: "dark", name: "Dark mode", icon: "dark", section: "Display", sizes: &[S11, S21], toggle: true },
    Tile { id: "rotate", name: "Rotation lock", icon: "rotate", section: "Display", sizes: &[S11, S21], toggle: true },
    Tile { id: "filter", name: "Color filter", icon: "filter", section: "Accessibility", sizes: &[S11, S21], toggle: true },
    Tile { id: "micmute", name: "Mute mic", icon: "mic", section: "Sound", sizes: &[S11, S21], toggle: true },
    Tile { id: "mono", name: "Mono audio", icon: "mono", section: "Sound", sizes: &[S11, S21], toggle: true },
    Tile { id: "awake", name: "Keep awake", icon: "awake", section: "Power", sizes: &[S11, S21], toggle: true },
    Tile { id: "output", name: "Sound output", icon: "airplay", section: "Sound", sizes: &[S21, S11, S41], toggle: false },
    Tile { id: "batt", name: "Battery", icon: "batt", section: "Devices", sizes: &[S21, S11, S22, S41], toggle: false },
];

/// Stands for every app the person added (see `apps`).
static APP: Tile = Tile { id: "app", name: "App", icon: "grid", section: "Apps", sizes: &[S11, S21], toggle: true };

pub fn tile(id: &str) -> Option<&'static Tile> {
    if super::apps::parts(id).is_some() {
        return Some(&APP);
    }
    CATALOG.iter().find(|tile| tile.id == id)
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub size: Size,
    /// Fixed cell (column, row), 0-based, set by dragging. None = flows into free space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<(u8, u16)>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub items: Vec<Item>,
    /// Slots of the old grouped Connectivity tile, read once to split it (see `sanitize`).
    #[serde(skip_serializing)]
    pub slots: [String; 4],
}

impl Default for Layout {
    fn default() -> Self {
        Self::starter(true)
    }
}

/// Grid height in rows.
pub fn rows(cells: &[Cell]) -> i32 {
    cells.iter().map(|cell| i32::from(cell.row) + i32::from(cell.h)).max().unwrap_or(0)
}

/// First used column and how many columns the tiles span.
pub fn columns(cells: &[Cell]) -> (i32, i32) {
    let first = cells.iter().map(|cell| cell.col).min().unwrap_or(0);
    let end = cells.iter().map(|cell| cell.col + cell.w).max().unwrap_or(0);
    (i32::from(first), i32::from(end - first))
}

/// Placed rectangle in cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub col: u8,
    pub row: u16,
    pub w: u8,
    pub h: u8,
}

struct Grid(Vec<[bool; COLS as usize]>);

impl Grid {
    fn free(&self, col: u8, row: u16, w: u8, h: u8) -> bool {
        (row..row + u16::from(h)).all(|r| {
            self.0.get(usize::from(r)).is_none_or(|line| line[usize::from(col)..usize::from(col + w)].iter().all(|used| !used))
        })
    }
    /// The first free cell in reading order within `cols` columns, now taken.
    fn fit(&mut self, cols: u8, w: u8, h: u8) -> Cell {
        let cell = (0u16..)
            .flat_map(|row| (0..=cols - w).map(move |col| (col, row)))
            .find(|&(col, row)| self.free(col, row, w, h))
            .map(|(col, row)| Cell { col, row, w, h })
            .unwrap_or(Cell { col: 0, row: 0, w, h });
        self.take(cell);
        cell
    }
    fn take(&mut self, cell: Cell) {
        let end = usize::from(cell.row) + usize::from(cell.h);
        if self.0.len() < end {
            self.0.resize(end, [false; COLS as usize]);
        }
        for line in &mut self.0[usize::from(cell.row)..end] {
            line[usize::from(cell.col)..usize::from(cell.col + cell.w)].fill(true);
        }
    }
}

impl Layout {
    /// Places every item: fixed ones first at their cell, the rest dense first-fit in list order.
    pub fn pack(&self) -> Vec<Cell> {
        let mut grid = Grid(Vec::new());
        let mut cells = vec![Cell { col: 0, row: 0, w: 1, h: 1 }; self.items.len()];
        for (index, item) in self.items.iter().enumerate() {
            if let Some((col, row)) = item.at {
                let (w, h) = item.size.dims();
                let cell = Cell { col: col.min(COLS - w), row, w, h };
                grid.take(cell);
                cells[index] = cell;
            }
        }
        for (index, item) in self.items.iter().enumerate().filter(|(_, item)| item.at.is_none()) {
            let (w, h) = item.size.dims();
            cells[index] = grid.fit(COLS, w, h);
        }
        cells
    }

    /// What a new user sees: no gaps in the 8 columns of the top edge or the 4 of a side edge.
    pub fn starter(battery: bool) -> Self {
        // Connections, the levels as large sliders, then what is reached for most, one tap each.
        // It fills 8 columns and the 4 of a side edge without a gap (see the test).
        let first: &[(&str, Size)] = if battery {
            &[("wifi", S21), ("bt", S21), ("vol", S22), ("bri", S22), ("batt", S21), ("output", S21), ("night", S11), ("focus", S11)]
        } else {
            // Windows can seldom dim the screen of a desktop PC.
            &[("wifi", S21), ("bt", S21), ("vol", S22), ("night", S21), ("output", S21), ("clip", S21), ("focus", S21), ("project", S11), ("record", S11)]
        };
        let last = [("dark", S11), ("micmute", S11), ("shot", S11), ("awake", S11), ("settings", S11), ("lock", S11)];
        Self {
            items: first.iter().chain(&last).map(|&(id, size)| Item { id: id.into(), size, at: None }).collect(),
            slots: Default::default(),
        }
    }

    /// The packed tiles in reading order, refilled into the 4 columns of a side edge.
    pub fn fold(packed: &[Cell]) -> Vec<Cell> {
        let mut order: Vec<usize> = (0..packed.len()).collect();
        order.sort_by_key(|&index| (packed[index].row, packed[index].col));
        let mut grid = Grid(Vec::new());
        let mut cells = packed.to_vec();
        for index in order {
            // Two of the three-cell tiles share a line there.
            let w = if packed[index].w == 3 { 2 } else { packed[index].w };
            cells[index] = grid.fit(FOLD, w, packed[index].h);
        }
        cells
    }

    /// The first row at or below `row` that no tile reaches across: there the grid can open for a list.
    pub fn seam(cells: &[Cell], mut row: i32) -> i32 {
        while let Some(end) = cells.iter().map(|cell| (i32::from(cell.row), i32::from(cell.row) + i32::from(cell.h))).filter(|(from, to)| *from < row && row < *to).map(|(_, to)| to).max() {
            row = end;
        }
        row
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }

    /// Fixes an item at a cell. Fixed items it overlaps lose their cell and flow into free space.
    pub fn place(&mut self, id: &str, col: u8, row: u16) {
        let Some(index) = self.index(id) else { return };
        let (w, h) = self.items[index].size.dims();
        let col = col.min(COLS - w);
        self.items[index].at = Some((col, row));
        for (other, item) in self.items.iter_mut().enumerate() {
            if other == index {
                continue;
            }
            if let Some((oc, or)) = item.at {
                let (ow, oh) = item.size.dims();
                if oc < col + w && col < oc + ow && or < row + u16::from(h) && row < or + u16::from(oh) {
                    item.at = None;
                }
            }
        }
        // Fixed items first so the flowing rest fill around them (stable order otherwise).
        self.items.sort_by_key(|item| item.at.is_none());
    }

    pub fn resize(&mut self, id: &str, size: Size) {
        let Some(index) = self.index(id) else { return };
        if !tile(id).is_some_and(|tile| tile.sizes.contains(&size)) || self.items[index].size == size {
            return;
        }
        self.items[index].size = size;
        if let Some((col, row)) = self.items[index].at {
            self.place(id, col, row);
        }
    }

    /// Next allowed size, wrapping (a tap on the resize grabber).
    pub fn cycle(&mut self, id: &str) {
        let (Some(index), Some(tile)) = (self.index(id), tile(id)) else { return };
        let current = tile.sizes.iter().position(|&size| size == self.items[index].size).unwrap_or(0);
        self.resize(id, tile.sizes[(current + 1) % tile.sizes.len()]);
    }

    /// Allowed size closest to a dragged span of `w` x `h` cells.
    pub fn nearest(id: &str, w: f32, h: f32) -> Option<Size> {
        let distance = |size: &Size| {
            let (sw, sh) = size.dims();
            (f32::from(sw) - w).hypot(f32::from(sh) - h)
        };
        tile(id)?.sizes.iter().copied().min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    pub fn add(&mut self, id: &str) {
        if let (None, Some(tile)) = (self.index(id), tile(id)) {
            self.items.push(Item { id: id.into(), size: tile.sizes[0], at: None });
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
    }

    #[cfg(test)]
    pub fn contains(&self, id: &str) -> bool {
        self.index(id).is_some()
    }

    /// Drops unknown tiles, duplicates and sizes the catalog no longer allows.
    pub fn sanitize(mut self) -> Self {
        // Layouts saved before the split hold one grouped "conn" tile: replace it with its slots
        // as separate 1x1 toggles, in slot order, where it was.
        if let Some(index) = self.index("conn") {
            let at = self.items[index].at;
            let keys: Vec<Item> = self
                .slots
                .iter()
                .filter(|key| tile(key).is_some() && !self.items.iter().any(|item| &item.id == *key))
                .enumerate()
                .map(|(offset, key)| Item {
                    id: key.clone(),
                    size: S11,
                    at: at.map(|(col, row)| ((col + u8::try_from(offset).unwrap_or(0)).min(COLS - 1), row)),
                })
                .collect();
            self.items.splice(index..=index, keys);
        }
        let mut seen = Vec::new();
        self.items.retain_mut(|item| {
            let Some(tile) = tile(&item.id) else { return false };
            if seen.contains(&item.id) {
                return false;
            }
            seen.push(item.id.clone());
            if !tile.sizes.contains(&item.size) {
                item.size = tile.sizes[0];
            }
            if let Some((col, row)) = item.at {
                item.at = Some((col.min(COLS - item.size.dims().0), row.min(64)));
            }
            true
        });
        self
    }
}

fn path() -> std::path::PathBuf {
    nubi_core::settings::data_dir().join("controls.json")
}

/// The saved layout, or the first one for a PC with or without a battery.
pub fn load(battery: bool) -> Layout {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|text| serde_json::from_str::<Layout>(&text).ok())
        .map(Layout::sanitize)
        .unwrap_or_else(|| Layout::starter(battery))
}

pub fn save(layout: &Layout) -> Result<(), String> {
    let path = path();
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(layout).map_err(|error| error.to_string())?;
    std::fs::write(&tmp, text).map_err(|error| error.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(layout: &Layout, id: &str) -> Cell {
        layout.pack()[layout.index(id).unwrap()]
    }

    #[test]
    fn default_layout_packs_dense_without_overlap() {
        let layout = Layout::default();
        let cells = layout.pack();
        for (i, a) in cells.iter().enumerate() {
            assert!(a.col + a.w <= COLS);
            for b in &cells[i + 1..] {
                let overlap = a.col < b.col + b.w && b.col < a.col + a.w && a.row < b.row + u16::from(b.h) && b.row < a.row + u16::from(a.h);
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
        assert_eq!(at(&layout, "wifi"), Cell { col: 0, row: 0, w: 2, h: 1 });
        assert_eq!(at(&layout, "vol"), Cell { col: 4, row: 0, w: 2, h: 2 });
        assert_eq!(at(&layout, "lock"), Cell { col: 7, row: 2, w: 1, h: 1 });
    }

    #[test]
    fn a_list_opens_between_rows_and_never_through_a_tile() {
        let cell = |col, row, w, h| Cell { col, row, w, h };
        assert_eq!(Layout::seam(&[cell(0, 0, 1, 1), cell(1, 0, 1, 1)], 1), 1);
        assert_eq!(Layout::seam(&[cell(0, 0, 1, 1), cell(1, 0, 1, 2), cell(2, 1, 1, 2)], 1), 3, "two tall tiles, one after the other");
    }

    #[test]
    fn the_first_layout_has_no_gaps_on_any_edge() {
        for battery in [true, false] {
            let packed = Layout::starter(battery).pack();
            for (cells, width) in [(packed.clone(), i32::from(COLS)), (Layout::fold(&packed), i32::from(FOLD))] {
                let used: i32 = cells.iter().map(|cell| i32::from(cell.w) * i32::from(cell.h)).sum();
                assert_eq!(columns(&cells), (0, width));
                assert_eq!(used, width * rows(&cells), "battery {battery}, {width} columns");
            }
        }
    }

    #[test]
    fn a_saved_layout_loses_only_quick_launch() {
        let json = r#"{"items":[{"id":"wifi","size":"1x1","at":[2,1]},{"id":"launch","size":"4x1","at":[0,3]},{"id":"batt","size":"4x1"},{"id":"vol","size":"1x2","at":[5,0]}]}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().sanitize();
        let item = |id: &str, size, at| Item { id: id.into(), size, at };
        assert_eq!(layout.items, [item("wifi", S11, Some((2, 1))), item("batt", S41, None), item("vol", S12, Some((5, 0)))]);
        assert!(tile("launch").is_none(), "it is not in the gallery either");
    }

    #[test]
    fn an_app_of_the_person_is_a_tile_like_any_other() {
        let app = "app:Paint\nC:\\Tools\\paint.exe";
        let mut layout = Layout { items: Vec::new(), slots: Default::default() };
        layout.add(app);
        layout.add(app);
        layout.cycle(app);
        let saved = serde_json::to_string(&layout).unwrap();
        let layout = serde_json::from_str::<Layout>(&saved).unwrap().sanitize();
        assert_eq!(layout.items, [Item { id: app.into(), size: S21, at: None }]);
        let broken = Layout { items: vec![Item { id: "app:Paint".into(), size: S11, at: None }], slots: Default::default() };
        assert!(broken.sanitize().items.is_empty());
    }

    #[test]
    fn the_notch_wraps_the_columns_in_use() {
        let item = |id: &str, size, at| Item { id: id.into(), size, at };
        let mut layout = Layout { items: vec![item("wifi", S11, Some((2, 0))), item("output", S21, Some((3, 1)))], slots: Default::default() };
        assert_eq!(columns(&layout.pack()), (2, 3));
        layout.items.clear();
        assert_eq!(columns(&layout.pack()), (0, 0));
    }

    #[test]
    fn fold_keeps_every_tile_in_four_columns_without_overlap() {
        let mut layout = Layout::default();
        layout.place("batt", 4, 0);
        let packed = layout.pack();
        let cells = Layout::fold(&packed);
        for (i, a) in cells.iter().enumerate() {
            assert_eq!((a.w, a.h), (if packed[i].w == 3 { 2 } else { packed[i].w }, packed[i].h));
            assert!(a.col + a.w <= FOLD);
            for b in &cells[i + 1..] {
                let overlap = a.col < b.col + b.w && b.col < a.col + a.w && a.row < b.row + u16::from(b.h) && b.row < a.row + u16::from(a.h);
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn place_fixes_item_and_frees_overlapped_fixed_items() {
        let mut layout = Layout::default();
        layout.place("night", 0, 3);
        layout.place("dark", 0, 3);
        assert_eq!(layout.items[0].id, "dark");
        assert_eq!(layout.items.iter().find(|item| item.id == "night").unwrap().at, None);
        assert_eq!(at(&layout, "dark"), Cell { col: 0, row: 3, w: 1, h: 1 });
        layout.place("batt", 7, 5);
        assert_eq!(at(&layout, "batt").col, 6, "clamped so it stays inside the grid");
    }

    #[test]
    fn resize_only_allows_catalog_sizes_and_cycles() {
        let mut layout = Layout::default();
        layout.resize("dark", S42);
        assert_eq!(at(&layout, "dark").w, 1);
        layout.cycle("dark");
        assert_eq!(at(&layout, "dark").w, 2);
        layout.cycle("dark");
        assert_eq!(at(&layout, "dark").w, 1);
        assert_eq!(Layout::nearest("vol", 2.2, 0.9), Some(S21));
        assert_eq!(Layout::nearest("vol", 3.6, 1.4), Some(S41));
    }

    #[test]
    fn add_remove_and_sanitize() {
        let mut layout = Layout::default();
        layout.remove("batt");
        assert!(!layout.contains("batt"));
        layout.add("batt");
        layout.add("batt");
        assert_eq!(layout.items.iter().filter(|item| item.id == "batt").count(), 1);
        let json = r#"{"items":[{"id":"cast","size":"1x1"},{"id":"vol","size":"4x2"},{"id":"vol","size":"1x1"}],"slots":["wifi","nope","",""]}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().sanitize();
        assert_eq!(layout.items, vec![Item { id: "vol".into(), size: S12, at: None }]);
    }

    #[test]
    fn saved_conn_tile_splits_into_separate_toggles() {
        let json = r#"{"items":[{"id":"conn","size":"2x2","at":[2,1]},{"id":"share","size":"1x1"},{"id":"vol","size":"1x2"}],"slots":["wifi","bt","share",""]}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().sanitize();
        let ids: Vec<&str> = layout.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["wifi", "bt", "share", "vol"], "share was already a tile, so it is not added twice");
        assert_eq!(layout.items[0].at, Some((2, 1)));
        assert_eq!(layout.items[1].at, Some((3, 1)));
    }
}
