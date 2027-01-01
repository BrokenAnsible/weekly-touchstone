//! What the event log says about everything recorded and streamed so far, on a page that
//! only this computer can open. It only reads the log.

mod chart;
mod page;
mod server;
mod streams;
mod totals;

pub use server::serve;
pub use streams::{Ending, Stream, streams};
pub use totals::{Filter, History, Period, TagTotal, Totals};
