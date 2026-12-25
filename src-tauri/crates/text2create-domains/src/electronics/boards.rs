//! Reviewed board definitions, compiled into the application.
//!
//! Each definition is a JSON file in `boards/` with the sources of its data
//! and what was and was not verified against them. Projects refer to a
//! definition by its identifier; its pins are not copied into projects.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;
use text2create_ir::scalar::Decimal;

use super::voltage::Voltage;

/// The board definitions of this build.
const DEFINITIONS: &[&str] = &[include_str!("../../boards/esp32-devkit-v1.json")];

/// A development board as its definition describes it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardDefinition {
    /// The identifier that projects use, such as `esp32_devkit_v1`.
    pub id: String,
    /// The name shown to the user.
    pub name: String,
    /// The microcontroller.
    pub chip: String,
    /// The voltage of the GPIO signals. Signals above it are incompatible.
    pub io_voltage: Decimal,
    /// Pins that supply power, with their voltage.
    pub supplies: Vec<Supply>,
    /// Ground pins.
    pub grounds: Vec<String>,
    /// Other pins, such as a reset pin, that are inputs.
    pub other_pins: Vec<OtherPin>,
    /// The GPIOs on the board's headers.
    pub gpios: Vec<Gpio>,
    /// How firmware tools identify the board.
    pub firmware: FirmwareIds,
    /// Facts about the pins, with their sources.
    pub notes: Vec<String>,
    pub sources: Vec<Source>,
    pub review: Review,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    pub pin: String,
    pub voltage: Decimal,
    pub note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtherPin {
    pub pin: String,
    pub note: String,
}

/// A GPIO and its capabilities.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gpio {
    pub gpio: u8,
    /// The label printed on the board.
    pub label: String,
    /// The pin can only be an input.
    pub input_only: bool,
    /// The ADC channel, such as `ADC1_CH0`.
    pub adc: Option<String>,
    pub dac: bool,
    /// The touch sensor channel.
    pub touch: Option<u8>,
    /// The chip reads the pin at reset to choose how it starts.
    pub strapping: bool,
    /// A use that the pin usually has on this board, such as the serial
    /// console.
    pub reserved: Option<String>,
}

impl Gpio {
    /// The pin name that projects use: `GPIO<n>`.
    pub fn name(&self) -> String {
        format!("GPIO{}", self.gpio)
    }
}

/// How firmware tools identify a board (used by the `embedded` domain).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirmwareIds {
    pub arduino: ArduinoBoard,
    pub esp_idf: EspIdfTarget,
}

/// The board in the Arduino core: its FQBN is `<platform>:<board>`, followed
/// by board options.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArduinoBoard {
    /// The platform, `<vendor>:<architecture>`, such as `esp32:esp32`.
    pub platform: String,
    /// The board identifier in the platform, such as `esp32doit-devkit-v1`.
    pub board: String,
    /// The board options that builds may set, by menu, with their values.
    pub options: BTreeMap<String, Vec<String>>,
    pub note: String,
}

/// The chip target of ESP-IDF, such as `esp32`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EspIdfTarget {
    pub target: String,
    pub note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub title: String,
    pub url: String,
    pub covers: String,
}

/// What was verified against the sources, and what was not.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub verified: String,
    pub unverified: String,
}

/// A pin of a board, as the domain's rules see it.
#[derive(Debug, Clone, Copy)]
pub enum BoardPin<'a> {
    Gpio(&'a Gpio),
    Supply(Voltage),
    Ground,
    /// An input that is not a GPIO, such as the reset pin.
    Other,
}

impl BoardDefinition {
    /// The pin with this name, such as `GPIO4`, `3V3`, or `GND`.
    pub fn pin(&self, name: &str) -> Option<BoardPin<'_>> {
        if let Some(gpio) = self.gpios.iter().find(|g| g.name() == name) {
            return Some(BoardPin::Gpio(gpio));
        }
        if let Some(supply) = self.supplies.iter().find(|s| s.pin == name) {
            return Some(BoardPin::Supply(Voltage::of(&supply.voltage)));
        }
        if self.grounds.iter().any(|g| g == name) {
            return Some(BoardPin::Ground);
        }
        self.other_pins
            .iter()
            .any(|p| p.pin == name)
            .then_some(BoardPin::Other)
    }

    /// The voltage of the GPIO signals.
    pub fn io_voltage(&self) -> Voltage {
        Voltage::of(&self.io_voltage)
    }

    /// Every pin name of the board.
    pub fn pin_names(&self) -> Vec<String> {
        self.gpios
            .iter()
            .map(Gpio::name)
            .chain(self.supplies.iter().map(|s| s.pin.clone()))
            .chain(self.grounds.iter().cloned())
            .chain(self.other_pins.iter().map(|p| p.pin.clone()))
            .collect()
    }
}

/// The board definitions of this build.
pub fn definitions() -> &'static [BoardDefinition] {
    static PARSED: OnceLock<Vec<BoardDefinition>> = OnceLock::new();
    PARSED.get_or_init(|| {
        DEFINITIONS
            .iter()
            .map(|json| serde_json::from_str(json).expect("board definitions are valid"))
            .collect()
    })
}

/// The board definition with this identifier.
pub fn definition(id: &str) -> Option<&'static BoardDefinition> {
    definitions().iter().find(|d| d.id == id)
}
