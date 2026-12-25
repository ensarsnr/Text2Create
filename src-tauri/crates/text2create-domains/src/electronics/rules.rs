//! The rules of the `electronics` domain that span records.
//!
//! - Every endpoint of a net is a pin of a board or component.
//! - A pin is in at most one net. Board supply and ground pins are one node
//!   each and may appear in several nets.
//! - A net with ground only connects ground pins.
//! - A net with a board supply only connects component power pins, whose
//!   supply range includes the supply voltage, and no other supply voltage.
//! - Component power pins are only connected to a board supply.
//! - In a net with a board signal pin: a component pin that must be driven
//!   is not on an input-only pin; an analog output is on a pin with an ADC,
//!   and an analog input on a pin with a DAC; and a component that drives
//!   the net does so at no more than the board's I/O voltage.
//!
//! Only accepted and proposed entities are checked; rejected ones are
//! ignored.

use std::collections::BTreeMap;

use text2create_ir::FieldPath;
use text2create_ir::domain::DomainError;
use text2create_ir::ids::EntityId;
use text2create_ir::model::{DecisionStatus, ProjectDocument};

use super::boards::{self, BoardDefinition, BoardPin};
use super::voltage::Voltage;
use super::{Board, Component, DOMAIN, Net, PinFunction};

/// A board or component, decoded from its payload.
enum Part {
    Board(&'static BoardDefinition),
    Component(Component),
}

/// What a net's endpoint is.
#[derive(Clone, Copy)]
enum Pin<'p> {
    Board(BoardPin<'p>, &'static BoardDefinition),
    Component(PinFunction),
}

pub(super) fn check(document: &ProjectDocument) -> Result<(), DomainError> {
    let mut parts: BTreeMap<EntityId, Part> = BTreeMap::new();
    let mut nets: Vec<(usize, Net)> = Vec::new();
    for (index, entity) in document.entities.iter().enumerate() {
        if entity.kind.domain() != DOMAIN
            || matches!(entity.status, DecisionStatus::Rejected { .. })
        {
            continue;
        }
        let data = entity.data.as_value();
        let decode_error = |_| DomainError::invalid_at(data_path(index), "unreadable payload");
        match entity.kind.name() {
            "board" => {
                let board: Board = serde_json::from_value(data.clone()).map_err(decode_error)?;
                let definition = boards::definition(&board.definition)
                    .ok_or_else(|| DomainError::invalid_at(data_path(index), "unknown board"))?;
                parts.insert(entity.id, Part::Board(definition));
            }
            "component" => {
                let component: Component =
                    serde_json::from_value(data.clone()).map_err(decode_error)?;
                parts.insert(entity.id, Part::Component(component));
            }
            "net" => nets.push((
                index,
                serde_json::from_value(data.clone()).map_err(decode_error)?,
            )),
            _ => {}
        }
    }

    // The first net of each pin that is not a board supply or ground.
    let mut used: BTreeMap<(EntityId, &str), &str> = BTreeMap::new();
    for (index, net) in &nets {
        let mut pins = Vec::with_capacity(net.endpoints.len());
        for (i, endpoint) in net.endpoints.iter().enumerate() {
            let at = data_path(*index).key("endpoints").index(i);
            let name = endpoint.pin.as_str();
            let pin = match parts.get(&endpoint.entity) {
                None => {
                    return Err(DomainError::invalid_at(
                        at.key("entity"),
                        "a net connects pins of boards and components that are not rejected",
                    ));
                }
                Some(Part::Board(definition)) => {
                    let pin = definition.pin(name).ok_or_else(|| {
                        DomainError::invalid_at(
                            at.key("pin"),
                            format!(
                                "{} has no pin `{name}`; its pins are {}",
                                definition.name,
                                definition.pin_names().join(", ")
                            ),
                        )
                    })?;
                    Pin::Board(pin, definition)
                }
                Some(Part::Component(component)) => {
                    let pin = component
                        .pins
                        .iter()
                        .find(|p| p.name.as_str() == name)
                        .ok_or_else(|| {
                            DomainError::invalid_at(
                                at.key("pin"),
                                format!("{} has no pin `{name}`", component.designator.as_str()),
                            )
                        })?;
                    Pin::Component(pin.function)
                }
            };
            let shared = matches!(pin, Pin::Board(BoardPin::Supply(_) | BoardPin::Ground, _));
            if !shared && let Some(other) = used.insert((endpoint.entity, name), net.name.as_str())
            {
                return Err(DomainError::invalid_at(
                    at,
                    format!(
                        "the pin `{name}` of {} is already in the net `{other}`",
                        describe(&parts, endpoint.entity)
                    ),
                ));
            }
            pins.push((at, endpoint.entity, name, pin));
        }
        check_net(net, &pins, &parts)?;
    }
    Ok(())
}

type NetPin<'a, 'p> = (FieldPath, EntityId, &'a str, Pin<'p>);

fn check_net(
    net: &Net,
    pins: &[NetPin<'_, '_>],
    parts: &BTreeMap<EntityId, Part>,
) -> Result<(), DomainError> {
    let name = net.name.as_str();
    let is_ground = |pin: &Pin<'_>| {
        matches!(
            pin,
            Pin::Board(BoardPin::Ground, _) | Pin::Component(PinFunction::Ground)
        )
    };
    // Ground only connects ground.
    if pins.iter().any(|(.., pin)| is_ground(pin))
        && let Some((at, entity, pin_name, _)) = pins.iter().find(|(.., pin)| !is_ground(pin))
    {
        return Err(DomainError::invalid_at(
            at.clone(),
            format!(
                "the net `{name}` connects ground to the pin `{pin_name}` of {}, which is not ground",
                describe(parts, *entity)
            ),
        ));
    }

    let supplies: Vec<Voltage> = pins
        .iter()
        .filter_map(|(.., pin)| match pin {
            Pin::Board(BoardPin::Supply(v), _) => Some(*v),
            _ => None,
        })
        .collect();
    if let Some(&supply) = supplies.first() {
        for (at, entity, pin_name, pin) in pins {
            match pin {
                Pin::Board(BoardPin::Supply(v), _) if *v != supply => {
                    return Err(DomainError::invalid_at(
                        at.clone(),
                        format!("the net `{name}` connects supplies of {supply} and {v}"),
                    ));
                }
                Pin::Board(BoardPin::Supply(_), _) => {}
                Pin::Component(PinFunction::PowerIn) => {
                    let Some(Part::Component(component)) = parts.get(entity) else {
                        unreachable!("component pins belong to components");
                    };
                    let range = component
                        .supply
                        .as_ref()
                        .expect("components with power pins have a supply range");
                    let (min, max) = (Voltage::of(&range.min), Voltage::of(&range.max));
                    if supply < min || supply > max {
                        return Err(DomainError::invalid_at(
                            at.clone(),
                            format!(
                                "the net `{name}` supplies {supply} to {}, which needs {min} to {max}",
                                component.designator.as_str()
                            ),
                        ));
                    }
                }
                _ => {
                    return Err(DomainError::invalid_at(
                        at.clone(),
                        format!(
                            "the net `{name}` connects a supply to the pin `{pin_name}` of {}, which is not a power input",
                            describe(parts, *entity)
                        ),
                    ));
                }
            }
        }
        return Ok(());
    }

    // Power inputs need a board supply.
    if let Some((at, entity, pin_name, _)) = pins
        .iter()
        .find(|(.., pin)| matches!(pin, Pin::Component(PinFunction::PowerIn)))
    {
        if pins.iter().any(|(.., pin)| matches!(pin, Pin::Board(..))) {
            return Err(DomainError::invalid_at(
                at.clone(),
                format!(
                    "the net `{name}` connects the power pin `{pin_name}` of {} to a board pin that is not a supply",
                    describe(parts, *entity)
                ),
            ));
        }
        return Ok(());
    }

    // Signals between board pins and component pins.
    for (at, entity, pin_name, pin) in pins {
        let Pin::Component(function) = pin else {
            continue;
        };
        let Some(Part::Component(component)) = parts.get(entity) else {
            unreachable!("component pins belong to components");
        };
        for (_, _, board_pin_name, board_pin) in pins {
            let Pin::Board(board_pin, definition) = board_pin else {
                continue;
            };
            let what = format!(
                "the pin `{pin_name}` of {} ({})",
                component.designator.as_str(),
                function_name(*function)
            );
            let problem = match board_pin {
                BoardPin::Gpio(gpio) if function.needs_driver() && gpio.input_only => {
                    Some(format!(
                        "{board_pin_name} ({}) can only be an input, but {what} must be driven",
                        gpio.label
                    ))
                }
                BoardPin::Other if function.needs_driver() => Some(format!(
                    "{board_pin_name} is not a GPIO and cannot drive {what}"
                )),
                BoardPin::Gpio(gpio)
                    if *function == PinFunction::AnalogOut && gpio.adc.is_none() =>
                {
                    Some(format!(
                        "{board_pin_name} ({}) has no ADC, but {what} must be measured",
                        gpio.label
                    ))
                }
                BoardPin::Gpio(gpio) if *function == PinFunction::AnalogIn && !gpio.dac => {
                    Some(format!(
                        "{board_pin_name} ({}) has no DAC, but {what} needs an analog voltage",
                        gpio.label
                    ))
                }
                _ => None,
            };
            if let Some(problem) = problem {
                return Err(DomainError::invalid_at(
                    at.clone(),
                    format!("in the net `{name}`, {problem}"),
                ));
            }
            if function.drives()
                && let Some(volts) = &component.logic_voltage
                && Voltage::of(volts) > definition.io_voltage()
            {
                return Err(DomainError::invalid_at(
                    at.clone(),
                    format!(
                        "in the net `{name}`, {what} drives {} signals, but {board_pin_name} of {} works at {}",
                        Voltage::of(volts),
                        definition.name,
                        definition.io_voltage()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn data_path(index: usize) -> FieldPath {
    FieldPath::root().key("entities").index(index).key("data")
}

fn describe(parts: &BTreeMap<EntityId, Part>, entity: EntityId) -> String {
    match parts.get(&entity) {
        Some(Part::Board(definition)) => definition.name.clone(),
        Some(Part::Component(component)) => component.designator.as_str().to_owned(),
        None => entity.to_string(),
    }
}

fn function_name(function: PinFunction) -> &'static str {
    match function {
        PinFunction::PowerIn => "power input",
        PinFunction::Ground => "ground",
        PinFunction::DigitalIn => "digital input",
        PinFunction::DigitalOut => "digital output",
        PinFunction::Bidirectional => "bidirectional",
        PinFunction::AnalogIn => "analog input",
        PinFunction::AnalogOut => "analog output",
        PinFunction::PwmIn => "PWM input",
        PinFunction::I2cSda => "I2C data",
        PinFunction::I2cScl => "I2C clock",
        PinFunction::UartRx => "serial input",
        PinFunction::UartTx => "serial output",
    }
}
