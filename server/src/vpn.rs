//! the vpn is a container of its own here, and the programs that need it have no other way out. nothing to switch
use std::sync::atomic::AtomicBool;

pub const NONE: &str = "a VPN";
pub const PRIVATE: &str = "Atlas VPN";
/// only windows closes atlas in the middle of something
pub static LEAVING: AtomicBool = AtomicBool::new(false);

pub struct Vpn;

impl Vpn {
    pub fn switches(&self) -> bool {
        false
    }
}
