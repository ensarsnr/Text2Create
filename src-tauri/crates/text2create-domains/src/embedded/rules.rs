//! The rules of the `embedded` domain that span records.
//!
//! - A firmware targets an `electronics.board` entity that is not rejected.
//! - Its sources are `embedded.sketch` or `embedded.source` artifacts; a
//!   sketch is an `.ino` file, only for the Arduino framework.
//! - Each signal uses a GPIO of the board's definition that can do what the
//!   signal needs: not an input-only pin for a signal the firmware drives, a
//!   pin with an ADC for an analog input, and a pin with a DAC for an analog
//!   output.
//! - Where the signal's pin is in a net of the electronics design, every
//!   component pin in that net is compatible with the signal, for example a
//!   digital input of a component for a digital output of the firmware.
//! - A build builds a firmware that is not rejected, with a supported
//!   framework and toolchain combination: `arduino` with `arduino_cli`, and
//!   `esp_idf` with `esp_idf`.
//! - An Arduino CLI build names the board of the firmware: the platform and
//!   board of the FQBN are those of the board definition, and its board
//!   options are ones the definition lists. An ESP-IDF build uses the
//!   definition's target.
//!
//! Only accepted and proposed records are checked; rejected ones are ignored.

use std::collections::BTreeMap;

use text2create_ir::FieldPath;
use text2create_ir::domain::DomainError;
use text2create_ir::ids::EntityId;
use text2create_ir::model::{DecisionStatus, Entity, ProjectDocument};

use super::{Build, DOMAIN, Firmware, Fqbn, Framework, SignalMode, Toolchain};
use crate::electronics::boards::{self, BoardDefinition, BoardPin};
use crate::electronics::{self, Board, Component, Net, PinFunction};

pub(super) fn check(document: &ProjectDocument) -> Result<(), DomainError> {
    let entities: BTreeMap<EntityId, &Entity> =
        document.entities.iter().map(|e| (e.id, e)).collect();
    let mut firmwares: BTreeMap<EntityId, Firmware> = BTreeMap::new();
    let mut builds: Vec<(usize, Build)> = Vec::new();
    for (index, entity) in document.entities.iter().enumerate() {
        if entity.kind.domain() != DOMAIN || rejected(entity) {
            continue;
        }
        let data = entity.data.as_value().clone();
        let unreadable = |_| DomainError::invalid_at(data_path(index), "unreadable payload");
        match entity.kind.name() {
            "firmware" => {
                let firmware: Firmware = serde_json::from_value(data).map_err(unreadable)?;
                check_firmware(document, &entities, index, &firmware)?;
                firmwares.insert(entity.id, firmware);
            }
            "build" => builds.push((index, serde_json::from_value(data).map_err(unreadable)?)),
            _ => {}
        }
    }
    for (index, build) in builds {
        check_build(&entities, &firmwares, index, &build)?;
    }
    Ok(())
}

fn check_firmware(
    document: &ProjectDocument,
    entities: &BTreeMap<EntityId, &Entity>,
    index: usize,
    firmware: &Firmware,
) -> Result<(), DomainError> {
    let at = |key: &str| data_path(index).key(key);
    let definition = board_definition(entities, firmware.board)
        .map_err(|message| DomainError::invalid_at(at("board"), message))?;

    for (position, id) in firmware.sources.iter().enumerate() {
        let error =
            |message: String| DomainError::invalid_at(at("sources").index(position), message);
        let Some(artifact) = document.artifacts.iter().find(|a| a.id == *id) else {
            return Err(error(format!("the artifact {id} does not exist")));
        };
        match (artifact.kind.domain(), artifact.kind.name()) {
            (DOMAIN, "source") => {}
            (DOMAIN, "sketch") => {
                if firmware.framework != Framework::Arduino {
                    return Err(error(format!(
                        "the sketch {} is only for the Arduino framework",
                        artifact.path.as_str()
                    )));
                }
                if !artifact.path.as_str().ends_with(".ino") {
                    return Err(error(format!(
                        "the sketch {} is not an .ino file",
                        artifact.path.as_str()
                    )));
                }
            }
            _ => {
                return Err(error(format!(
                    "the artifact {} is a `{}`, not an embedded.sketch or embedded.source",
                    artifact.path.as_str(),
                    artifact.kind.as_str()
                )));
            }
        }
    }

    let nets = nets_of(document, entities)?;
    for (position, signal) in firmware.signals.iter().enumerate() {
        let error =
            |message: String| DomainError::invalid_at(at("signals").index(position), message);
        let name = signal.name.as_str();
        let pin_name = signal.pin.as_str();
        let gpio = match definition.pin(pin_name) {
            None => {
                return Err(error(format!(
                    "the board {} has no pin `{pin_name}`; its pins: {}",
                    definition.name,
                    definition.pin_names().join(", ")
                )));
            }
            Some(BoardPin::Gpio(gpio)) => gpio,
            Some(_) => {
                return Err(error(format!(
                    "the signal `{name}` needs a GPIO, but {pin_name} is not one"
                )));
            }
        };
        let pin = format!("{pin_name} ({})", gpio.label);
        let mode = signal.mode;
        let problem = if mode.drives() && gpio.input_only {
            Some("can only be an input")
        } else if mode == SignalMode::AnalogIn && gpio.adc.is_none() {
            Some("has no ADC")
        } else if mode == SignalMode::AnalogOut && !gpio.dac {
            Some("has no DAC")
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(error(format!(
                "the signal `{name}` ({}) cannot use {pin}, which {problem}",
                mode.label()
            )));
        }
        for (net, components) in nets
            .iter()
            .filter(|(net, _)| net_has_pin(net, firmware.board, pin_name))
        {
            for endpoint in &net.endpoints {
                let Some(component) = components.get(&endpoint.entity) else {
                    continue;
                };
                let Some(function) = component
                    .pins
                    .iter()
                    .find(|p| p.name.as_str() == endpoint.pin.as_str())
                    .map(|p| p.function)
                else {
                    continue;
                };
                if !compatible(mode, function) {
                    return Err(error(format!(
                        "the signal `{name}` ({}) on {pin} does not match the pin `{}` of {} \
                         ({}) that the net `{}` connects it to",
                        mode.label(),
                        endpoint.pin.as_str(),
                        component.designator.as_str(),
                        function.label(),
                        net.name.as_str()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn check_build(
    entities: &BTreeMap<EntityId, &Entity>,
    firmwares: &BTreeMap<EntityId, Firmware>,
    index: usize,
    build: &Build,
) -> Result<(), DomainError> {
    let at = |key: &str| data_path(index).key(key);
    let Some(firmware) = firmwares.get(&build.firmware) else {
        let message = match entities.get(&build.firmware) {
            Some(entity) if rejected(entity) && is_kind(entity, DOMAIN, "firmware") => {
                "the firmware is rejected".to_owned()
            }
            Some(entity) => format!(
                "expected an embedded.firmware, not a `{}`",
                entity.kind.as_str()
            ),
            None => format!("the firmware {} does not exist", build.firmware),
        };
        return Err(DomainError::invalid_at(at("firmware"), message));
    };
    let toolchain = &build.toolchain;
    let supported = matches!(
        (firmware.framework, toolchain),
        (Framework::Arduino, Toolchain::ArduinoCli(_)) | (Framework::EspIdf, Toolchain::EspIdf(_))
    );
    if !supported {
        return Err(DomainError::invalid_at(
            at("toolchain"),
            format!(
                "the framework `{}` cannot be built with the toolchain `{}`; supported: \
                 arduino with arduino_cli, esp_idf with esp_idf",
                firmware.framework.name(),
                toolchain.name()
            ),
        ));
    }
    let definition = board_definition(entities, firmware.board)
        .expect("the board of a checked firmware has a definition");
    let ids = &definition.firmware;
    match toolchain {
        Toolchain::ArduinoCli(arduino) => {
            let at = || at("toolchain").key("arduino_cli").key("fqbn");
            let fqbn = Fqbn::parse(arduino.fqbn.as_str())
                .map_err(|message| DomainError::invalid_at(at(), message))?;
            let platform = format!("{}:{}", fqbn.vendor, fqbn.architecture);
            if platform != ids.arduino.platform || fqbn.board != ids.arduino.board {
                return Err(DomainError::invalid_at(
                    at(),
                    format!(
                        "the board {} is {}:{} in Arduino CLI, not {platform}:{}",
                        definition.name, ids.arduino.platform, ids.arduino.board, fqbn.board
                    ),
                ));
            }
            for (menu, value) in fqbn.options {
                let Some(values) = ids.arduino.options.get(menu) else {
                    let menus: Vec<&str> = ids.arduino.options.keys().map(String::as_str).collect();
                    return Err(DomainError::invalid_at(
                        at(),
                        format!(
                            "the board option `{menu}` is not known for {}; known options: {}",
                            definition.name,
                            menus.join(", ")
                        ),
                    ));
                };
                if !values.iter().any(|v| v == value) {
                    return Err(DomainError::invalid_at(
                        at(),
                        format!(
                            "the board option `{menu}` has no value `{value}`; its values: {}",
                            values.join(", ")
                        ),
                    ));
                }
            }
        }
        Toolchain::EspIdf(idf) => {
            if idf.target.as_str() != ids.esp_idf.target {
                return Err(DomainError::invalid_at(
                    at("toolchain").key("esp_idf").key("target"),
                    format!(
                        "the ESP-IDF target of the board {} is {}",
                        definition.name, ids.esp_idf.target
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The definition of the board entity `id`, or why it is not a usable board.
fn board_definition(
    entities: &BTreeMap<EntityId, &Entity>,
    id: EntityId,
) -> Result<&'static BoardDefinition, String> {
    let Some(entity) = entities.get(&id) else {
        return Err(format!("the board {id} does not exist"));
    };
    if !is_kind(entity, electronics::DOMAIN, "board") {
        return Err(format!(
            "expected an electronics.board, not a `{}`",
            entity.kind.as_str()
        ));
    }
    if rejected(entity) {
        return Err("the board is rejected".to_owned());
    }
    let board: Board = serde_json::from_value(entity.data.as_value().clone())
        .map_err(|_| "the board is unreadable".to_owned())?;
    boards::definition(&board.definition).ok_or_else(|| "unknown board definition".to_owned())
}

/// A net of the electronics design and the components it connects.
type NetWithComponents = (Net, BTreeMap<EntityId, Component>);

/// The nets of the electronics design, each with the components it connects.
fn nets_of(
    document: &ProjectDocument,
    entities: &BTreeMap<EntityId, &Entity>,
) -> Result<Vec<NetWithComponents>, DomainError> {
    let mut nets = Vec::new();
    for (index, entity) in document.entities.iter().enumerate() {
        if !is_kind(entity, electronics::DOMAIN, "net") || rejected(entity) {
            continue;
        }
        let unreadable = |_| DomainError::invalid_at(data_path(index), "unreadable payload");
        let net: Net =
            serde_json::from_value(entity.data.as_value().clone()).map_err(unreadable)?;
        let mut components = BTreeMap::new();
        for endpoint in &net.endpoints {
            let Some(part) = entities.get(&endpoint.entity) else {
                continue;
            };
            if is_kind(part, electronics::DOMAIN, "component") && !rejected(part) {
                let component: Component =
                    serde_json::from_value(part.data.as_value().clone()).map_err(unreadable)?;
                components.insert(endpoint.entity, component);
            }
        }
        nets.push((net, components));
    }
    Ok(nets)
}

fn net_has_pin(net: &Net, board: EntityId, pin: &str) -> bool {
    net.endpoints
        .iter()
        .any(|e| e.entity == board && e.pin.as_str() == pin)
}

/// Whether a component pin with `function` can be connected to a firmware
/// signal with `mode`.
fn compatible(mode: SignalMode, function: PinFunction) -> bool {
    use PinFunction as P;
    match mode {
        SignalMode::DigitalIn => matches!(function, P::DigitalOut | P::Bidirectional),
        SignalMode::DigitalOut => matches!(function, P::DigitalIn | P::Bidirectional | P::PwmIn),
        SignalMode::PwmOut => matches!(function, P::PwmIn | P::DigitalIn),
        SignalMode::AnalogIn => function == P::AnalogOut,
        SignalMode::AnalogOut => function == P::AnalogIn,
        SignalMode::I2cSda => function == P::I2cSda,
        SignalMode::I2cScl => function == P::I2cScl,
        SignalMode::UartRx => function == P::UartTx,
        SignalMode::UartTx => function == P::UartRx,
    }
}

fn is_kind(entity: &Entity, domain: &str, name: &str) -> bool {
    entity.kind.domain() == domain && entity.kind.name() == name
}

fn rejected(entity: &Entity) -> bool {
    matches!(entity.status, DecisionStatus::Rejected { .. })
}

fn data_path(index: usize) -> FieldPath {
    FieldPath::root().key("entities").index(index).key("data")
}
