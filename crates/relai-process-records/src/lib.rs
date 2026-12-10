//! Pure owner-attested process evidence, independent of OS APIs and transports.
//!
//! A caller must verify owner, workspace, latest generation/revision and
//! completeness before constructing the admitted scope or fence. These structs
//! are data, not authorization. This library cannot start, stop or discover
//! processes, access a filesystem or network, or register a callable MCP tool.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod evidence;
pub mod exec_receipt;
mod process_list_projection;
mod process_roster_lifecycle;
mod stock_list;

pub use evidence::{Phase, Record, Row, Scope};
pub use process_list_projection::{
    MAX_LIST_LIMIT, Projection, Selection, Snapshot, project as project_process_list,
};
pub use process_roster_lifecycle::{
    Batch, Change, Completeness, Event, Fence, Fold, Roster, fold as fold_process_roster,
};

pub use stock_list::{StockList, StockOrder, StockSelection};
