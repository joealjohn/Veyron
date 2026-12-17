//! Veyron core: Windows data collection with no UI dependencies.

pub mod actions;
pub mod admin;
pub mod connections;
pub mod pages;
mod clock;
mod cycles;
pub mod cputemp;
mod gpu;
pub mod health;
pub mod history;
pub mod instance;
mod meta;
mod net;
mod nt;
mod paths;
mod sampler;
pub mod services;
pub mod settings;
pub mod startup;
pub mod taskmgr;
mod system;
mod windows_of;

pub use meta::{IconImage, MetaStore};
pub use gpu::{AdapterUse, EngineStat, GpuStat, ProcEngine};
pub use pages::{Reply, Request, spawn_pages};
pub use sampler::{Category, Frame, FrameSlot, HIDDEN, HISTORY_LEN, History, INTERVAL_MS, MEMORY_CAP_MB, MONITORS, ProcInfo, Readings, Snapshot, spawn_sampler};
pub use system::{Drive, SystemInfo, system_info};
pub fn system_elevated() -> bool { system::is_elevated() }
