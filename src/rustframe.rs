//! Participating applications read this preference before creating their window.
//! No desktop capture, input interception or separate caption windows.
use super::{read, save};
pub fn enabled() -> bool {
    read("captions.txt").trim() != "off"
}
pub fn toggle() {
    save("captions.txt", if enabled() { "off" } else { "on" });
}
