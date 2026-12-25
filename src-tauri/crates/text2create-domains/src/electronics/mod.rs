//! The `electronics` domain (#30, ADR-0029): boards, components, their pins,
//! and the nets that connect them.
//!
//! - `electronics.board`: a development board, by the identifier of a
//!   reviewed board definition ([`boards`]), which lists its pins and their
//!   capabilities.
//! - `electronics.component`: a part with named pins, each with a function,
//!   its supply voltage range, and the voltage of its signals.
//! - `electronics.net`: pins of boards and components that are connected.
//!
//! Payloads are checked one by one when they are written; the rules that
//! span records (pin capabilities, voltages, shorts, and pins used twice)
//! are checked for the whole project. Rejected entities are
//! ignored by the rules.

pub mod boards;
mod rules;
pub mod voltage;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use text2create_ir::FieldPath;
use text2create_ir::domain::{
    DomainCodec, DomainError, EntityPayload, NormalizedPayload, normalize_typed,
};
use text2create_ir::ids::{EntityId, RecordRef};
use text2create_ir::model::ProjectDocument;
use text2create_ir::scalar::{Decimal, Text};

use voltage::Voltage;

/// The identifier of the domain.
pub const DOMAIN: &str = "electronics";

/// The version of the domain's payloads.
pub const VERSION: u32 = 1;

/// The most pins of a component, and the most endpoints of a net.
pub const MAX_PINS: usize = 256;

/// The `electronics` domain codec.
#[derive(Debug, Default, Clone, Copy)]
pub struct Electronics;

impl DomainCodec for Electronics {
    fn id(&self) -> &'static str {
        DOMAIN
    }

    fn version(&self) -> u32 {
        VERSION
    }

    fn entity_kinds(&self) -> &'static [&'static str] {
        &["board", "component", "net"]
    }

    fn normalize_entity(&self, kind: &str, data: &Value) -> Result<NormalizedPayload, DomainError> {
        match kind {
            "board" => normalize_typed::<Board>(data),
            "component" => normalize_typed::<Component>(data),
            "net" => normalize_typed::<Net>(data),
            other => Err(DomainError::UnknownKind(other.to_owned())),
        }
    }

    fn check_project(&self, document: &ProjectDocument) -> Result<(), DomainError> {
        rules::check(document)
    }
}

/// `electronics.board`: a board with a reviewed definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    /// The identifier of the board definition, such as `esp32_devkit_v1`.
    pub definition: String,
}

impl EntityPayload for Board {
    fn validate(&self) -> Result<(), DomainError> {
        if boards::definition(&self.definition).is_none() {
            let known: Vec<&str> = boards::definitions()
                .iter()
                .map(|d| d.id.as_str())
                .collect();
            return Err(DomainError::invalid_at(
                FieldPath::root().key("definition"),
                format!(
                    "unknown board definition; known definitions: {}",
                    known.join(", ")
                ),
            ));
        }
        Ok(())
    }
}

/// `electronics.component`: a part with named pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// The reference designator, such as `U2` or `Q1`.
    pub designator: Text<16>,
    /// The part, such as `SHT31 breakout`.
    pub part: Text<120>,
    /// The voltage range of its power pins. Required if it has any.
    #[serde(deserialize_with = "present")]
    pub supply: Option<VoltageRange>,
    /// The voltage of its signals. Required if it has signal pins.
    #[serde(deserialize_with = "present")]
    pub logic_voltage: Option<Decimal>,
    /// Its pins, sorted by name.
    pub pins: Vec<ComponentPin>,
}

/// A voltage range, in volts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoltageRange {
    pub min: Decimal,
    pub max: Decimal,
}

/// A pin of a component.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentPin {
    /// The pin's name, such as `SDA` or `VIN`.
    pub name: Text<32>,
    pub function: PinFunction,
}

/// What a component's pin does. Inputs and outputs are seen from the
/// component: a `digital_in` pin is driven by the pin it is connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinFunction {
    /// Receives supply power.
    PowerIn,
    Ground,
    /// Reads a digital signal.
    DigitalIn,
    /// Drives a digital signal.
    DigitalOut,
    /// Reads and drives a digital signal, such as a 1-Wire data pin.
    Bidirectional,
    /// Reads an analog voltage.
    AnalogIn,
    /// Drives an analog voltage, such as a sensor output.
    AnalogOut,
    /// Reads a PWM signal, such as a fan's speed input.
    PwmIn,
    I2cSda,
    I2cScl,
    /// Receives serial data.
    UartRx,
    /// Sends serial data.
    UartTx,
}

impl PinFunction {
    /// The function in words, such as `digital input`.
    pub fn label(self) -> &'static str {
        match self {
            Self::PowerIn => "power input",
            Self::Ground => "ground",
            Self::DigitalIn => "digital input",
            Self::DigitalOut => "digital output",
            Self::Bidirectional => "bidirectional",
            Self::AnalogIn => "analog input",
            Self::AnalogOut => "analog output",
            Self::PwmIn => "PWM input",
            Self::I2cSda => "I2C data",
            Self::I2cScl => "I2C clock",
            Self::UartRx => "serial input",
            Self::UartTx => "serial output",
        }
    }

    /// Whether the pin is a signal, not power or ground.
    pub fn is_signal(self) -> bool {
        !matches!(self, Self::PowerIn | Self::Ground)
    }

    /// Whether the pin needs the pin it is connected to to drive it.
    pub fn needs_driver(self) -> bool {
        matches!(
            self,
            Self::DigitalIn
                | Self::Bidirectional
                | Self::PwmIn
                | Self::I2cSda
                | Self::I2cScl
                | Self::UartRx
        )
    }

    /// Whether the pin drives a signal at the component's logic voltage.
    pub fn drives(self) -> bool {
        matches!(
            self,
            Self::DigitalOut
                | Self::Bidirectional
                | Self::AnalogOut
                | Self::I2cSda
                | Self::I2cScl
                | Self::UartTx
        )
    }
}

impl EntityPayload for Component {
    fn validate(&self) -> Result<(), DomainError> {
        let at = |key: &str| FieldPath::root().key(key);
        if !valid_designator(self.designator.as_str()) {
            return Err(DomainError::invalid_at(
                at("designator"),
                "expected uppercase letters followed by digits, such as U2",
            ));
        }
        if self.pins.is_empty() || self.pins.len() > MAX_PINS {
            return Err(DomainError::invalid_at(
                at("pins"),
                format!("a component has 1 to {MAX_PINS} pins"),
            ));
        }
        if !self.pins.windows(2).all(|p| p[0].name < p[1].name) {
            return Err(DomainError::invalid_at(
                at("pins"),
                "pins must be sorted by name and unique",
            ));
        }
        let powered = self.pins.iter().any(|p| p.function == PinFunction::PowerIn);
        match &self.supply {
            None if powered => {
                return Err(DomainError::invalid_at(
                    at("supply"),
                    "a component with power pins needs its supply range",
                ));
            }
            Some(range) => {
                let (min, max) = (Voltage::of(&range.min), Voltage::of(&range.max));
                if !min.is_positive() || min > max {
                    return Err(DomainError::invalid_at(
                        at("supply"),
                        "the supply range must be positive, with min at most max",
                    ));
                }
            }
            None => {}
        }
        let signals = self.pins.iter().any(|p| p.function.is_signal());
        match &self.logic_voltage {
            None if signals => Err(DomainError::invalid_at(
                at("logic_voltage"),
                "a component with signal pins needs its logic voltage",
            )),
            Some(volts) if !Voltage::of(volts).is_positive() => Err(DomainError::invalid_at(
                at("logic_voltage"),
                "the logic voltage must be positive",
            )),
            _ => Ok(()),
        }
    }
}

/// Designators: one to four uppercase letters, then one to five digits.
fn valid_designator(designator: &str) -> bool {
    let letters = designator
        .bytes()
        .take_while(u8::is_ascii_uppercase)
        .count();
    let digits = &designator[letters..];
    (1..=4).contains(&letters)
        && (1..=5).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `electronics.net`: connected pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Net {
    /// The net's name, such as `I2C_SDA` or `3V3`.
    pub name: Text<32>,
    /// The connected pins, at least two, sorted by entity and pin.
    pub endpoints: Vec<Endpoint>,
}

/// A pin of a board or component.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    /// The board or component.
    pub entity: EntityId,
    /// The pin's name: a pin of the component, or of the board's
    /// definition, such as `GPIO21`, `3V3`, or `GND`.
    pub pin: Text<32>,
}

impl EntityPayload for Net {
    fn validate(&self) -> Result<(), DomainError> {
        let at = FieldPath::root().key("endpoints");
        if self.endpoints.len() < 2 || self.endpoints.len() > MAX_PINS {
            return Err(DomainError::invalid_at(
                at,
                format!("a net connects 2 to {MAX_PINS} pins"),
            ));
        }
        if !self.endpoints.windows(2).all(|e| e[0] < e[1]) {
            return Err(DomainError::invalid_at(
                at,
                "endpoints must be sorted by entity and pin, and unique",
            ));
        }
        Ok(())
    }

    fn references(&self) -> Vec<RecordRef> {
        let mut entities: Vec<EntityId> = self.endpoints.iter().map(|e| e.entity).collect();
        entities.dedup();
        entities.into_iter().map(RecordRef::Entity).collect()
    }
}

/// An optional field that must be present, as `null` when it has no value,
/// like the optional fields of the Project IR.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}
