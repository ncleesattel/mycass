//! A saved session: the telescope, the flattener, the cell, the spider and the
//! collimation and spot settings.
//!
//! Older files that contain only a [`DesignInput`] still open.

use serde::{Deserialize, Serialize};

use crate::cell::CellSetup;
use crate::flattener::FlattenerReport;
use crate::optics::DesignInput;
use crate::spot::SpotSettings;
use crate::star::StarSettings;

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub mycass_setup: u32,
    pub design: DesignInput,
    pub collimation: StarSettings,
    pub spots: SpotSettings,
    pub flattener_on: bool,
    pub spacing_offset_mm: f64,
    pub flattener: Option<FlattenerReport>,
    pub cell_on: bool,
    pub cell: CellSetup,
    pub spider_on: bool,
    pub spider_thickness_mm: f64,
}

pub enum Loaded {
    Setup(Setup),
    /// A prescription saved before full sessions existed.
    Design(DesignInput),
}

pub fn parse(bytes: &[u8]) -> Result<Loaded, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("Could not read the file: {error}"))?;
    if value.get("mycass_setup").is_some() {
        serde_json::from_value(value)
            .map(Loaded::Setup)
            .map_err(|error| format!("Could not read the setup: {error}"))
    } else {
        serde_json::from_value(value)
            .map(Loaded::Design)
            .map_err(|error| format!("Could not read the design: {error}"))
    }
}

pub fn to_json(setup: &Setup) -> Result<String, String> {
    serde_json::to_string_pretty(setup)
        .map_err(|error| format!("Could not encode the setup: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::DesignInput;

    #[test]
    fn a_setup_round_trips_and_an_old_design_still_opens() {
        let setup = Setup {
            mycass_setup: VERSION,
            design: DesignInput::default(),
            collimation: StarSettings::default(),
            spots: SpotSettings::default(),
            flattener_on: false,
            spacing_offset_mm: 0.0,
            flattener: None,
            cell_on: true,
            cell: CellSetup::default(),
            spider_on: true,
            spider_thickness_mm: 1.5,
        };
        let text = to_json(&setup).unwrap();
        let Loaded::Setup(back) = parse(text.as_bytes()).unwrap() else {
            panic!("expected a setup");
        };
        assert_eq!(back, setup);

        let old = serde_json::to_vec(&DesignInput::default()).unwrap();
        let Loaded::Design(design) = parse(&old).unwrap() else {
            panic!("expected a bare design");
        };
        assert_eq!(design, DesignInput::default());
    }
}
