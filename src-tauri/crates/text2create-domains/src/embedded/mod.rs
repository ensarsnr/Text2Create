//! The `embedded` domain (#44, ADR-0030): firmware for a board of the
//! `electronics` domain, how it is built, and which board pins its signals
//! use.
//!
//! - `embedded.firmware`: a firmware project. It targets an
//!   `electronics.board` entity by reference, names its framework, lists its
//!   source artifacts, and maps its logical signals to pins of the board.
//! - `embedded.build`: how a firmware is built: the toolchain, the board
//!   identifier the toolchain uses, and the version of the platform.
//!
//! Artifact kinds: `embedded.sketch` (an Arduino sketch, `.ino`) and
//! `embedded.source` (any other source file). Action kinds:
//! `embedded.generate_firmware` and `embedded.compile_firmware`. Check kind:
//! `embedded.compile`.
//!
//! The electronics domain owns boards, pins, and nets; this domain owns the
//! firmware target, framework, toolchain, and build configuration, and the
//! mapping of signals to pins, which it checks against the board definition
//! and the nets of the electronics design. Rejected entities are ignored by
//! the rules.

mod rules;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use text2create_ir::FieldPath;
use text2create_ir::domain::{
    DomainCodec, DomainError, EntityPayload, NormalizedPayload, normalize_typed,
};
use text2create_ir::ids::{ArtifactId, EntityId, RecordRef};
use text2create_ir::model::ProjectDocument;
use text2create_ir::scalar::Text;

/// The identifier of the domain.
pub const DOMAIN: &str = "embedded";

/// The version of the domain's payloads.
pub const VERSION: u32 = 1;

/// The most signals of a firmware.
pub const MAX_SIGNALS: usize = 64;

/// The most source artifacts of a firmware.
pub const MAX_SOURCES: usize = 64;

/// The `embedded` domain codec.
#[derive(Debug, Default, Clone, Copy)]
pub struct Embedded;

impl DomainCodec for Embedded {
    fn id(&self) -> &'static str {
        DOMAIN
    }

    fn version(&self) -> u32 {
        VERSION
    }

    fn entity_kinds(&self) -> &'static [&'static str] {
        &["build", "firmware"]
    }

    fn artifact_kinds(&self) -> &'static [&'static str] {
        &["sketch", "source"]
    }

    fn action_kinds(&self) -> &'static [&'static str] {
        &["compile_firmware", "generate_firmware"]
    }

    fn check_kinds(&self) -> &'static [&'static str] {
        &["compile"]
    }

    fn normalize_entity(&self, kind: &str, data: &Value) -> Result<NormalizedPayload, DomainError> {
        match kind {
            "build" => normalize_typed::<Build>(data),
            "firmware" => normalize_typed::<Firmware>(data),
            other => Err(DomainError::UnknownKind(other.to_owned())),
        }
    }

    fn check_project(&self, document: &ProjectDocument) -> Result<(), DomainError> {
        rules::check(document)
    }
}

/// `embedded.firmware`: a firmware project for a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    /// The `electronics.board` entity the firmware runs on.
    pub board: EntityId,
    pub framework: Framework,
    /// Its source artifacts, sorted and unique. Empty until they exist.
    pub sources: Vec<ArtifactId>,
    /// Its signals, sorted by name.
    pub signals: Vec<Signal>,
}

/// The framework a firmware is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Framework {
    /// The Arduino core for the board's chip.
    Arduino,
    /// Espressif's IoT Development Framework.
    EspIdf,
}

impl Framework {
    fn name(self) -> &'static str {
        match self {
            Self::Arduino => "arduino",
            Self::EspIdf => "esp_idf",
        }
    }
}

/// A logical signal of the firmware and the board pin it uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    /// The name the firmware uses, such as `FAN_PWM`: letters, digits, and
    /// underscores, not starting with a digit.
    pub name: Text<32>,
    /// The board pin, such as `GPIO25`.
    pub pin: Text<32>,
    pub mode: SignalMode,
}

/// How the firmware uses a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalMode {
    DigitalIn,
    DigitalOut,
    /// Measures a voltage with the pin's ADC.
    AnalogIn,
    /// Outputs a voltage with the pin's DAC.
    AnalogOut,
    PwmOut,
    I2cSda,
    I2cScl,
    UartRx,
    UartTx,
}

impl SignalMode {
    /// Whether the firmware drives the pin.
    pub fn drives(self) -> bool {
        !matches!(self, Self::DigitalIn | Self::AnalogIn | Self::UartRx)
    }

    /// The mode in words, such as `PWM output`.
    pub fn label(self) -> &'static str {
        match self {
            Self::DigitalIn => "digital input",
            Self::DigitalOut => "digital output",
            Self::AnalogIn => "analog input",
            Self::AnalogOut => "analog output",
            Self::PwmOut => "PWM output",
            Self::I2cSda => "I2C data",
            Self::I2cScl => "I2C clock",
            Self::UartRx => "serial input",
            Self::UartTx => "serial output",
        }
    }
}

impl EntityPayload for Firmware {
    fn validate(&self) -> Result<(), DomainError> {
        let at = |key: &str| FieldPath::root().key(key);
        if self.sources.len() > MAX_SOURCES {
            return Err(DomainError::invalid_at(
                at("sources"),
                format!("a firmware has at most {MAX_SOURCES} sources"),
            ));
        }
        if !self.sources.windows(2).all(|s| s[0] < s[1]) {
            return Err(DomainError::invalid_at(
                at("sources"),
                "sources must be sorted and unique",
            ));
        }
        if self.signals.len() > MAX_SIGNALS {
            return Err(DomainError::invalid_at(
                at("signals"),
                format!("a firmware has at most {MAX_SIGNALS} signals"),
            ));
        }
        if !self.signals.windows(2).all(|s| s[0].name < s[1].name) {
            return Err(DomainError::invalid_at(
                at("signals"),
                "signals must be sorted by name and unique",
            ));
        }
        for (index, signal) in self.signals.iter().enumerate() {
            if !valid_identifier(signal.name.as_str()) {
                return Err(DomainError::invalid_at(
                    at("signals").index(index).key("name"),
                    "expected letters, digits, and underscores, not starting with a digit",
                ));
            }
            if let Some(other) = self.signals[..index]
                .iter()
                .find(|s| s.pin.as_str() == signal.pin.as_str())
            {
                return Err(DomainError::invalid_at(
                    at("signals").index(index).key("pin"),
                    format!(
                        "the pin {} is already used by the signal `{}`",
                        signal.pin.as_str(),
                        other.name.as_str()
                    ),
                ));
            }
        }
        Ok(())
    }

    fn references(&self) -> Vec<RecordRef> {
        std::iter::once(RecordRef::Entity(self.board))
            .chain(self.sources.iter().copied().map(RecordRef::Artifact))
            .collect()
    }
}

/// `embedded.build`: how a firmware is built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    /// The `embedded.firmware` entity it builds.
    pub firmware: EntityId,
    pub toolchain: Toolchain,
}

/// The toolchain of a build and its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Toolchain {
    ArduinoCli(ArduinoCli),
    EspIdf(EspIdf),
}

impl Toolchain {
    fn name(&self) -> &'static str {
        match self {
            Self::ArduinoCli(_) => "arduino_cli",
            Self::EspIdf(_) => "esp_idf",
        }
    }
}

/// A build with Arduino CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArduinoCli {
    /// The fully qualified board name, with the board options the build
    /// sets: `VENDOR:ARCHITECTURE:BOARD_ID[:MENU_ID=OPTION_ID[,...]]`.
    pub fqbn: Text<200>,
    /// The version of the platform (the board's Arduino core), such as
    /// `4.0.0`.
    pub platform_version: Text<32>,
}

/// A build with ESP-IDF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EspIdf {
    /// The chip target, as `idf.py set-target` names it, such as `esp32`.
    pub target: Text<32>,
    /// The ESP-IDF version, such as `6.1.1`.
    pub version: Text<32>,
}

impl EntityPayload for Build {
    fn validate(&self) -> Result<(), DomainError> {
        let at = |keys: &[&str]| {
            keys.iter()
                .fold(FieldPath::root().key("toolchain"), |path, key| {
                    path.key(key)
                })
        };
        match &self.toolchain {
            Toolchain::ArduinoCli(arduino) => {
                Fqbn::parse(arduino.fqbn.as_str()).map_err(|message| {
                    DomainError::invalid_at(at(&["arduino_cli", "fqbn"]), message)
                })?;
                if !valid_version(arduino.platform_version.as_str()) {
                    return Err(DomainError::invalid_at(
                        at(&["arduino_cli", "platform_version"]),
                        VERSION_FORMAT,
                    ));
                }
            }
            Toolchain::EspIdf(idf) => {
                let target = idf.target.as_str();
                if !target
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                {
                    return Err(DomainError::invalid_at(
                        at(&["esp_idf", "target"]),
                        "expected lowercase letters and digits, such as esp32",
                    ));
                }
                if !valid_version(idf.version.as_str()) {
                    return Err(DomainError::invalid_at(
                        at(&["esp_idf", "version"]),
                        VERSION_FORMAT,
                    ));
                }
            }
        }
        Ok(())
    }

    fn references(&self) -> Vec<RecordRef> {
        vec![RecordRef::Entity(self.firmware)]
    }
}

/// A fully qualified board name of Arduino CLI, split into its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fqbn<'a> {
    pub vendor: &'a str,
    pub architecture: &'a str,
    pub board: &'a str,
    /// The board options, by menu, in the order given.
    pub options: Vec<(&'a str, &'a str)>,
}

impl<'a> Fqbn<'a> {
    /// Parses `VENDOR:ARCHITECTURE:BOARD_ID[:MENU_ID=OPTION_ID[,...]]`. Each
    /// identifier has letters, digits, `_`, `-`, or `.`; a menu appears once.
    pub fn parse(fqbn: &'a str) -> Result<Self, String> {
        const FORMAT: &str = "expected VENDOR:ARCHITECTURE:BOARD_ID[:MENU_ID=OPTION_ID[,...]], \
                              such as esp32:esp32:esp32doit-devkit-v1";
        let parts: Vec<&str> = fqbn.split(':').collect();
        let [vendor, architecture, board, rest @ ..] = parts.as_slice() else {
            return Err(FORMAT.to_owned());
        };
        if rest.len() > 1 || ![vendor, architecture, board].iter().all(|p| valid_id(p)) {
            return Err(FORMAT.to_owned());
        }
        let mut options = Vec::new();
        if let Some(list) = rest.first() {
            for option in list.split(',') {
                let Some((menu, value)) = option.split_once('=') else {
                    return Err(FORMAT.to_owned());
                };
                if !valid_id(menu) || !valid_id(value) {
                    return Err(FORMAT.to_owned());
                }
                if options.iter().any(|(m, _)| *m == menu) {
                    return Err(format!("the board option `{menu}` is set twice"));
                }
                options.push((menu, value));
            }
        }
        Ok(Self {
            vendor,
            architecture,
            board,
            options,
        })
    }
}

const VERSION_FORMAT: &str = "expected a version such as 4.0.0 or 6.1";

/// `MAJOR.MINOR` or `MAJOR.MINOR.PATCH`, without leading zeros.
fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 9
                && p.chars().all(|c| c.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

/// An FQBN identifier: letters, digits, `_`, `-`, or `.`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A C identifier.
fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fqbns_are_parsed() {
        let fqbn =
            Fqbn::parse("esp32:esp32:esp32doit-devkit-v1:FlashFreq=80,UploadSpeed=921600").unwrap();
        assert_eq!(
            (fqbn.vendor, fqbn.architecture, fqbn.board),
            ("esp32", "esp32", "esp32doit-devkit-v1")
        );
        assert_eq!(
            fqbn.options,
            [("FlashFreq", "80"), ("UploadSpeed", "921600")]
        );
        for bad in [
            "esp32:esp32",
            "esp32::esp32doit-devkit-v1",
            "esp32:esp32:esp32doit-devkit-v1:",
            "esp32:esp32:esp32doit-devkit-v1:FlashFreq",
            "esp32:esp32:esp32doit-devkit-v1:FlashFreq=80:x",
            "esp32:esp32:esp32 devkit",
        ] {
            assert!(Fqbn::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            Fqbn::parse("a:b:c:X=1,X=2"),
            Err("the board option `X` is set twice".to_owned())
        );
    }

    #[test]
    fn versions_and_identifiers_are_checked() {
        for good in ["4.0.0", "6.1", "0.10.2"] {
            assert!(valid_version(good), "{good}");
        }
        for bad in ["4", "v6.1.1", "4.0.0-rc1", "04.0", "4..0", "4.0.0.1"] {
            assert!(!valid_version(bad), "{bad}");
        }
        assert!(valid_identifier("FAN_PWM") && valid_identifier("_x1"));
        assert!(!valid_identifier("1FAN") && !valid_identifier("FAN-PWM"));
    }
}
