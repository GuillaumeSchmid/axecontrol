#![allow(dead_code)] // removed once the driver consumes it (Task 7)

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// User-confirmed writable params: `(family, param_id)`. Load/save arrive in Task 11.
#[derive(Default, Serialize, Deserialize)]
pub struct Calibration {
    pub verified: BTreeSet<(String, u16)>,
}
