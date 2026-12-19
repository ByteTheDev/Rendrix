//! The table slot grid: which row and column each cell occupies once `colspan` and `rowspan`
//! are applied (the HTML "forming a table" algorithm), and the column tracks.

use crate::Engine;
use rendrix_css::{BoxSizing, ComputedStyle, Dim, Display, TableLayout, TrackItem, TrackSize};
use rendrix_dom::NodeId;
use std::collections::{HashMap, HashSet};

/// Pathological tables still lay out: columns and rows beyond these are clamped.
const MAX_COLUMNS: usize = 64;
const MAX_ROWSPAN: usize = 1000;

/// A column's requested width, from `<col>`/`<colgroup>` or a single-column cell.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ColumnWidth {
    /// Border-box width in px.
    pub px: Option<f32>,
    /// Percentage of the table width; wins over `px`.
    pub percent: Option<f32>,
}

impl ColumnWidth {
    fn add(&mut self, other: ColumnWidth) {
        let max = |a: Option<f32>, b: Option<f32>| match (a, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.px = max(self.px, other.px);
        self.percent = max(self.percent, other.percent);
    }
}

/// Zero-based position of a cell in its table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slot {
    pub row: usize,
    pub rows: usize,
    pub column: usize,
    pub columns: usize,
}

#[derive(Debug, Default)]
pub(crate) struct TableSlots {
    pub column_count: usize,
    /// One entry per column.
    pub widths: Vec<ColumnWidth>,
    /// Whether any cell declares a span; only then are cells placed explicitly.
    pub spanned: bool,
    pub cells: HashMap<NodeId, Slot>,
    /// Captions, in document order. They occupy the rows above the cells.
    pub captions: Vec<NodeId>,
    /// The cell covering each `(row, column)` slot, for collapsed borders.
    pub occupant: HashMap<(usize, usize), NodeId>,
    pub row_count: usize,
}

/// A cell's declared `colspan` and `rowspan` (`rowspan="0"` means "to the end of the row group").
pub(crate) fn declared_span(engine: &Engine, cell: NodeId) -> (usize, usize) {
    let attr = |name: &str| engine.doc.get_attr(cell, name).and_then(|v| v.trim().parse::<usize>().ok());
    (attr("colspan").filter(|n| *n > 0).unwrap_or(1).min(MAX_COLUMNS), attr("rowspan").unwrap_or(1).min(MAX_ROWSPAN))
}

fn display(engine: &Engine, id: NodeId) -> Option<Display> {
    engine.style_of(id).map(|s| s.display)
}

/// A `<col>` or `<colgroup>`'s declared width: CSS first, then the `width` attribute.
fn column_element_width(engine: &Engine, id: NodeId) -> ColumnWidth {
    match engine.style_of(id).map(|s| s.width) {
        Some(Dim::Px(v)) => return ColumnWidth { px: Some(v), percent: None },
        Some(Dim::Percent(p)) => return ColumnWidth { px: None, percent: Some(p) },
        _ => {}
    }
    let Some(attr) = engine.doc.get_attr(id, "width").map(str::trim) else { return ColumnWidth::default() };
    let number = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    match attr.strip_suffix('%') {
        Some(p) => ColumnWidth { px: None, percent: number(p) },
        None => ColumnWidth { px: number(attr.trim_end_matches("px")), percent: None },
    }
}

/// The columns declared by a `<col>` or `<colgroup>`, repeated by `span`.
fn declared_columns(engine: &Engine, id: NodeId, out: &mut Vec<ColumnWidth>) {
    let cols: Vec<NodeId> = engine.doc.child_elements(id).filter(|c| display(engine, *c) == Some(Display::TableColumn)).collect();
    if cols.is_empty() {
        let span = engine.doc.get_attr(id, "span").and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| *n > 0).unwrap_or(1);
        let width = column_element_width(engine, id);
        out.extend(std::iter::repeat_n(width, span.min(MAX_COLUMNS - out.len().min(MAX_COLUMNS))));
    } else {
        for c in cols {
            declared_columns(engine, c, out);
        }
    }
    out.truncate(MAX_COLUMNS);
}

/// The width a single-column cell asks of its column.
pub(crate) fn cell_width(style: &ComputedStyle) -> ColumnWidth {
    match style.width {
        Dim::Px(v) => {
            let extra = if style.box_sizing == BoxSizing::BorderBox {
                0.0
            } else {
                let pad = |i: usize| style.padding[i].px().unwrap_or(0.0);
                pad(1) + pad(3) + style.border_width[1] + style.border_width[3]
            };
            ColumnWidth { px: Some(v + extra), percent: None }
        }
        Dim::Percent(p) => ColumnWidth { px: None, percent: Some(p) },
        _ => ColumnWidth::default(),
    }
}

/// Grid tracks for the columns: sized by content, steered by requested widths.
///
/// `table-layout: fixed` takes the columns from the declarations alone: an explicit width is
/// used as-is (no content floor) and the columns that declare nothing share the rest equally.
///
/// `auto_width` is a table with no `width` of its own: it shrinks to fit (see
/// `boxtree::table_grid_style`), so a column's declared width is a ceiling over its content
/// rather than a share of a width the table does not have yet. Percentage columns have no
/// basis until the table's own width exists, so they size to their content.
pub(crate) fn tracks(widths: &[ColumnWidth], layout: TableLayout, auto_width: bool) -> Vec<TrackItem> {
    let any_auto = widths.iter().any(|w| w.px.is_none() && w.percent.is_none());
    let content_floor = |max: TrackSize| TrackSize::MinMax(Box::new(TrackSize::MinContent), Box::new(max));
    widths
        .iter()
        .map(|w| {
            TrackItem::Single(match (w.percent, w.px) {
                (Some(_), _) if auto_width => TrackSize::Auto,
                (Some(p), _) => TrackSize::Percent(p),
                (None, Some(px)) if layout == TableLayout::Fixed => TrackSize::Px(px),
                // An auto-width table treats a declared width as a floor the column may still
                // grow past for its content (a browser column's width is a minimum preference).
                (None, Some(px)) if auto_width => TrackSize::MinMax(Box::new(TrackSize::Px(px)), Box::new(TrackSize::Auto)),
                (None, Some(px)) if any_auto => content_floor(TrackSize::Px(px)),
                // Every column is sized: share the table width in proportion.
                (None, Some(px)) => TrackSize::Fr(px.max(1.0)),
                (None, None) if layout == TableLayout::Fixed => TrackSize::Fr(1.0),
                (None, None) => TrackSize::Auto,
            })
        })
        .collect()
}

/// A cell element, whether or not it is currently displayed.
pub(crate) fn is_cell(engine: &Engine, id: NodeId) -> bool {
    matches!(engine.doc.tag(id), Some("td" | "th")) || display(engine, id) == Some(Display::TableCell)
}

/// The table a cell or caption belongs to.
pub(crate) fn owning_table(engine: &Engine, id: NodeId) -> Option<NodeId> {
    let mut cur = engine.doc.parent(id);
    while let Some(p) = cur {
        match display(engine, p)? {
            Display::Table | Display::InlineTable => return Some(p),
            Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup | Display::Contents => cur = engine.doc.parent(p),
            _ => return None,
        }
    }
    None
}

impl TableSlots {
    pub fn build(engine: &Engine, table: NodeId) -> TableSlots {
        let mut out = TableSlots::default();
        // Row groups bound `rowspan`; consecutive rows directly in the table form one group.
        let mut groups: Vec<Vec<Vec<NodeId>>> = Vec::new();
        let mut loose: Vec<Vec<NodeId>> = Vec::new();
        let mut declared: Vec<ColumnWidth> = Vec::new();
        // Hidden cells take no slot, but a declared span anywhere keeps the table in explicit
        // placement so incremental updates stay on one code path while cells are toggled.
        let mut spanned = false;
        let mut cells_of = |row: NodeId| -> Vec<NodeId> {
            engine
                .doc
                .child_elements(row)
                .filter(|c| {
                    let (columns, rows) = declared_span(engine, *c);
                    spanned |= is_cell(engine, *c) && (columns > 1 || rows != 1);
                    display(engine, *c) == Some(Display::TableCell)
                })
                .collect()
        };
        for child in engine.doc.child_elements(table) {
            match display(engine, child) {
                Some(Display::TableRow) => loose.push(cells_of(child)),
                // A cell outside any row (invalid HTML the parser kept) starts its own row.
                Some(Display::TableCell) => {
                    let (columns, rows) = declared_span(engine, child);
                    out.spanned |= columns > 1 || rows != 1;
                    loose.push(vec![child]);
                }
                Some(Display::TableHeaderGroup | Display::TableRowGroup | Display::TableFooterGroup) => {
                    if !loose.is_empty() {
                        groups.push(std::mem::take(&mut loose));
                    }
                    groups.push(engine.doc.child_elements(child).filter(|r| display(engine, *r) == Some(Display::TableRow)).map(&mut cells_of).collect());
                }
                Some(Display::TableCaption) => out.captions.push(child),
                Some(Display::TableColumn | Display::TableColumnGroup) => declared_columns(engine, child, &mut declared),
                _ => {}
            }
        }
        if !loose.is_empty() {
            groups.push(loose);
        }
        out.spanned |= spanned;

        let mut first_row = 0;
        for group in groups {
            let mut taken: HashSet<(usize, usize)> = HashSet::new();
            let height = group.len();
            for (r, row) in group.into_iter().enumerate() {
                let mut column = 0;
                for cell in row {
                    let (colspan, rowspan) = declared_span(engine, cell);
                    while column < MAX_COLUMNS - 1 && taken.contains(&(r, column)) {
                        column += 1;
                    }
                    let columns = colspan.min(MAX_COLUMNS - column).max(1);
                    let rows = if rowspan == 0 { height - r } else { rowspan.min(height - r) };
                    for y in r..r + rows {
                        for x in column..column + columns {
                            taken.insert((y, x));
                            out.occupant.insert((first_row + y, x), cell);
                        }
                    }
                    out.cells.insert(cell, Slot { row: first_row + r, rows, column, columns });
                    out.column_count = out.column_count.max(column + columns);
                    column = (column + columns).min(MAX_COLUMNS - 1);
                }
            }
            first_row += height;
        }
        out.row_count = first_row;
        out.column_count = out.column_count.max(declared.len()).max(1);
        declared.resize(out.column_count, ColumnWidth::default());
        for (cell, slot) in &out.cells {
            if slot.columns == 1 {
                if let Some(style) = engine.style_of(*cell) {
                    declared[slot.column].add(cell_width(&style));
                }
            }
        }
        out.widths = declared;
        out
    }
}
