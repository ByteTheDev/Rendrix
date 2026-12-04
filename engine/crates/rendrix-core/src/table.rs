//! The table slot grid: which row and column each cell occupies once `colspan` and `rowspan`
//! are applied (the HTML "forming a table" algorithm, without column groups).

use crate::Engine;
use rendrix_css::Display;
use rendrix_dom::NodeId;
use std::collections::{HashMap, HashSet};

/// Pathological tables still lay out: columns and rows beyond these are clamped.
const MAX_COLUMNS: usize = 64;
const MAX_ROWSPAN: usize = 1000;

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
    /// Whether any cell declares a span; only then are cells placed explicitly.
    pub spanned: bool,
    pub cells: HashMap<NodeId, Slot>,
    /// Captions, in document order. They occupy the rows above the cells.
    pub captions: Vec<NodeId>,
}

/// A cell's declared `colspan` and `rowspan` (`rowspan="0"` means "to the end of the row group").
pub(crate) fn declared_span(engine: &Engine, cell: NodeId) -> (usize, usize) {
    let attr = |name: &str| engine.doc.get_attr(cell, name).and_then(|v| v.trim().parse::<usize>().ok());
    (attr("colspan").filter(|n| *n > 0).unwrap_or(1).min(MAX_COLUMNS), attr("rowspan").unwrap_or(1).min(MAX_ROWSPAN))
}

fn display(engine: &Engine, id: NodeId) -> Option<Display> {
    engine.style_of(id).map(|s| s.display)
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
                        }
                    }
                    out.cells.insert(cell, Slot { row: first_row + r, rows, column, columns });
                    out.column_count = out.column_count.max(column + columns);
                    column = (column + columns).min(MAX_COLUMNS - 1);
                }
            }
            first_row += height;
        }
        out.column_count = out.column_count.max(1);
        out
    }
}
