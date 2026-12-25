//! Tests of the `electronics` domain with an illustrative ESP32 project: the
//! payload checks of each entity kind and every rule that spans records.

use serde_json::{Value, json};
use text2create_domains::electronics::boards;
use text2create_domains::registry;
use text2create_ir::Project;

const FIXTURE: &str = "tests/fixtures/esp32-fan-controller.json";

fn fixture() -> Value {
    serde_json::from_slice(&std::fs::read(FIXTURE).unwrap()).unwrap()
}

fn load(value: &Value) -> Result<Project, String> {
    Project::load(
        serde_json::to_string_pretty(value).unwrap().as_bytes(),
        &registry(),
    )
    .map_err(|e| e.to_string())
}

fn id(n: u32) -> String {
    format!("ent_01a21c90-0000-7000-8000-0000000000{n:02}")
}

/// The index of the entity with identifier `n`.
fn entity(value: &mut Value, n: u32) -> &mut Value {
    let id = id(n);
    value["entities"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["id"] == id)
        .unwrap()
}

/// Loads the fixture after a change and returns the error.
fn error(change: impl FnOnce(&mut Value)) -> String {
    let mut value = fixture();
    change(&mut value);
    load(&value).expect_err("the change must be rejected")
}

#[track_caller]
fn assert_error(change: impl FnOnce(&mut Value), expected: &[&str]) {
    let error = error(change);
    for part in expected {
        assert!(error.contains(part), "`{error}` does not contain `{part}`");
    }
}

/// Replaces the endpoints of a net.
fn endpoints(net: u32, pins: &[(u32, &str)]) -> impl FnOnce(&mut Value) {
    let mut endpoints: Vec<Value> = pins
        .iter()
        .map(|(n, pin)| json!({ "entity": id(*n), "pin": pin }))
        .collect();
    endpoints.sort_by_key(|e| (e["entity"].to_string(), e["pin"].to_string()));
    move |value: &mut Value| entity(value, net)["data"]["endpoints"] = Value::Array(endpoints)
}

const BOARD: u32 = 21;
const SENSOR: u32 = 22;
const FAN: u32 = 23;
const LIGHT: u32 = 24;
const NET_3V3: u32 = 41;
const NET_GND: u32 = 42;
const NET_SDA: u32 = 43;
const NET_FAN: u32 = 45;
const NET_LIGHT: u32 = 46;

#[test]
fn the_esp32_example_is_valid_and_canonical() {
    let project = load(&fixture()).unwrap();
    assert_eq!(project.document().entities.len(), 10);
    // Loading and saving keeps the payloads as they are.
    let again = Project::load(project.to_canonical_json().as_bytes(), &registry()).unwrap();
    assert_eq!(again.document(), project.document());
}

#[test]
fn an_output_on_an_input_only_pin_is_rejected() {
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO34"), (FAN, "IN")]),
        &[
            "/entities/",
            "in the net `FAN`, GPIO34 (D34) can only be an input, but the pin `IN` of Q1 \
             (digital input) must be driven",
        ],
    );
    // I2C needs a pin that can drive the bus.
    assert_error(
        endpoints(NET_SDA, &[(BOARD, "GPIO36"), (SENSOR, "SDA")]),
        &["GPIO36 (VP) can only be an input, but the pin `SDA` of U2 (I2C data) must be driven"],
    );
    // The reset pin is not a GPIO.
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "EN"), (FAN, "IN")]),
        &["EN is not a GPIO and cannot drive the pin `IN` of Q1"],
    );
}

#[test]
fn analog_signals_need_an_adc_or_a_dac() {
    assert_error(
        endpoints(NET_LIGHT, &[(BOARD, "GPIO23"), (LIGHT, "AO")]),
        &["GPIO23 (D23) has no ADC, but the pin `AO` of U3 (analog output) must be measured"],
    );
    assert_error(
        |v| {
            entity(v, FAN)["data"]["pins"][1]["function"] = json!("analog_in");
            endpoints(NET_FAN, &[(BOARD, "GPIO27"), (FAN, "IN")])(v);
        },
        &["GPIO27 (D27) has no DAC, but the pin `IN` of Q1 (analog input) needs an analog voltage"],
    );
    // GPIO25 has a DAC.
    let mut value = fixture();
    entity(&mut value, FAN)["data"]["pins"][1]["function"] = json!("analog_in");
    load(&value).unwrap();
}

#[test]
fn signals_above_the_board_voltage_are_rejected() {
    assert_error(
        |v| entity(v, SENSOR)["data"]["logic_voltage"] = json!("5"),
        &[
            "in the net `I2C_SDA`, the pin `SDA` of U2 (I2C data) drives 5 V signals, but GPIO21 \
           of ESP32 DevKit V1 (DOIT, 30 pins) works at 3.3 V",
        ],
    );
    // A 5 V component that only reads the signal is not checked here.
    let mut value = fixture();
    entity(&mut value, FAN)["data"]["logic_voltage"] = json!("5");
    load(&value).unwrap();
}

#[test]
fn supplies_must_match_the_components_and_never_meet_ground() {
    // VIN is 5 V; this sensor accepts 2.4 V to 5.5 V, the light sensor 3 V
    // to 5.5 V.
    let mut value = fixture();
    endpoints(NET_3V3, &[(BOARD, "VIN"), (SENSOR, "VIN"), (LIGHT, "VCC")])(&mut value);
    load(&value).unwrap();
    assert_error(
        |v| {
            entity(v, LIGHT)["data"]["supply"] = json!({ "min": "4.5", "max": "5.5" });
        },
        &["the net `3V3` supplies 3.3 V to U3, which needs 4.5 V to 5.5 V"],
    );
    assert_error(
        endpoints(
            NET_3V3,
            &[
                (BOARD, "3V3"),
                (BOARD, "VIN"),
                (SENSOR, "VIN"),
                (LIGHT, "VCC"),
            ],
        ),
        &["the net `3V3` connects supplies of 3.3 V and 5 V"],
    );
    assert_error(
        endpoints(NET_GND, &[(BOARD, "GND"), (BOARD, "3V3"), (SENSOR, "GND")]),
        &[
            "the net `GND` connects ground to the pin `3V3` of ESP32 DevKit V1 (DOIT, 30 pins), \
           which is not ground",
        ],
    );
    assert_error(
        endpoints(NET_3V3, &[(BOARD, "3V3"), (SENSOR, "VIN"), (LIGHT, "AO")]),
        &["the net `3V3` connects a supply to the pin `AO` of U3, which is not a power input"],
    );
    // A component powered from a GPIO.
    assert_error(
        |v| {
            endpoints(NET_3V3, &[(BOARD, "3V3"), (SENSOR, "VIN")])(v);
            endpoints(NET_LIGHT, &[(BOARD, "GPIO34"), (LIGHT, "VCC")])(v);
        },
        &["the net `LIGHT` connects the power pin `VCC` of U3 to a board pin that is not a supply"],
    );
}

#[test]
fn a_pin_is_in_one_net_but_supplies_and_ground_are_shared() {
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO21"), (FAN, "IN")]),
        &["the pin `GPIO21` of ESP32 DevKit V1 (DOIT, 30 pins) is already in the net `I2C_SDA`"],
    );
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO25"), (SENSOR, "SDA")]),
        &["the pin `SDA` of U2 is already in the net `I2C_SDA`"],
    );
    // A second ground net with the board's GND is the same node.
    let mut value = fixture();
    endpoints(NET_GND, &[(BOARD, "GND"), (SENSOR, "GND"), (LIGHT, "GND")])(&mut value);
    let extra = json!({
        "id": id(47),
        "provenance": value["entities"][0]["provenance"].clone(),
        "kind": "electronics.net",
        "name": "Net GND fan",
        "status": { "state": "proposed" },
        "data": {
            "name": "GND_FAN",
            "endpoints": [{ "entity": id(BOARD), "pin": "GND" }, { "entity": id(FAN), "pin": "GND" }],
        },
    });
    value["entities"].as_array_mut().unwrap().push(extra);
    load(&value).unwrap();
}

#[test]
fn endpoints_must_be_pins_of_boards_and_components() {
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO6"), (FAN, "IN")]),
        &["ESP32 DevKit V1 (DOIT, 30 pins) has no pin `GPIO6`; its pins are GPIO36, GPIO39"],
    );
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO25"), (FAN, "OUT")]),
        &["Q1 has no pin `OUT`"],
    );
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO25"), (NET_SDA, "IN")]),
        &["a net connects pins of boards and components that are not rejected"],
    );
    // An entity that does not exist is caught by the core's reference check.
    assert!(error(endpoints(NET_FAN, &[(BOARD, "GPIO25"), (99, "IN")])).contains(&id(99)));
}

#[test]
fn rejected_entities_are_ignored() {
    // A rejected net may break the rules; it is not part of the design.
    let mut value = fixture();
    endpoints(NET_FAN, &[(BOARD, "GPIO34"), (FAN, "IN")])(&mut value);
    entity(&mut value, NET_FAN)["status"] =
        json!({ "state": "rejected", "by": "prv_01a21c90-0000-7000-8000-000000000004" });
    load(&value).unwrap();
    // A net may not use a rejected component.
    assert_error(
        |v| {
            entity(v, FAN)["status"] =
                json!({ "state": "rejected", "by": "prv_01a21c90-0000-7000-8000-000000000004" });
        },
        &["a net connects pins of boards and components that are not rejected"],
    );
}

#[test]
fn payloads_are_checked_one_by_one() {
    for (n, change, expected) in [
        (
            BOARD,
            json!({ "definition": "arduino_uno" }),
            "unknown board definition; known definitions: esp32_devkit_v1",
        ),
        (
            BOARD,
            json!({ "definition": "esp32_devkit_v1", "pins": [] }),
            "unknown field `pins`",
        ),
    ] {
        assert_error(|v| entity(v, n)["data"] = change, &[expected]);
    }
    let component_cases: Vec<(&str, Value, &str)> = vec![
        (
            "designator",
            json!("u2"),
            "expected uppercase letters followed by digits",
        ),
        (
            "designator",
            json!("SENSOR"),
            "expected uppercase letters followed by digits",
        ),
        ("pins", json!([]), "a component has 1 to 256 pins"),
        (
            "pins",
            json!([{ "name": "VIN", "function": "power_in" }, { "name": "GND", "function": "ground" }]),
            "pins must be sorted by name and unique",
        ),
        (
            "pins",
            json!([{ "name": "X", "function": "teleport" }]),
            "unknown variant `teleport`",
        ),
        (
            "supply",
            Value::Null,
            "a component with power pins needs its supply range",
        ),
        (
            "supply",
            json!({ "min": "5", "max": "3.3" }),
            "min at most max",
        ),
        (
            "supply",
            json!({ "min": "0", "max": "3.3" }),
            "must be positive",
        ),
        (
            "logic_voltage",
            Value::Null,
            "a component with signal pins needs its logic voltage",
        ),
        ("logic_voltage", json!("3.30"), "invalid decimal"),
    ];
    for (field, value, expected) in component_cases {
        assert_error(|v| entity(v, SENSOR)["data"][field] = value, &[expected]);
    }
    assert_error(
        |v| {
            entity(v, SENSOR)["data"]
                .as_object_mut()
                .unwrap()
                .remove("logic_voltage");
        },
        &["missing field `logic_voltage`"],
    );
    assert_error(
        endpoints(NET_FAN, &[(BOARD, "GPIO25")]),
        &["a net connects 2 to 256 pins"],
    );
    assert_error(
        |v| {
            let endpoints = &mut entity(v, NET_FAN)["data"]["endpoints"];
            let first = endpoints[0].clone();
            endpoints.as_array_mut().unwrap().push(first);
        },
        &["endpoints must be sorted by entity and pin, and unique"],
    );
}

#[test]
fn the_board_definition_is_complete_and_cites_its_sources() {
    let definitions = boards::definitions();
    assert_eq!(definitions.len(), 1);
    let board = &definitions[0];
    assert_eq!(board.id, "esp32_devkit_v1");
    // The 30 header pins: 25 GPIOs, 3V3, VIN, EN, and two GND pins, which
    // are one node.
    assert_eq!(board.gpios.len(), 25);
    assert_eq!(board.pin_names().len(), 29);
    let mut gpios: Vec<u8> = board.gpios.iter().map(|g| g.gpio).collect();
    gpios.sort_unstable();
    gpios.dedup();
    assert_eq!(gpios.len(), 25, "no GPIO is listed twice");
    // The flash pins are not on the headers.
    assert!(gpios.iter().all(|g| !(6..=11).contains(g)));
    // Facts from the ESP-IDF GPIO summary and the hardware design
    // guidelines.
    for gpio in &board.gpios {
        assert_eq!(
            gpio.input_only,
            (34..=39).contains(&gpio.gpio),
            "GPIO{}",
            gpio.gpio
        );
        assert_eq!(gpio.dac, [25, 26].contains(&gpio.gpio), "GPIO{}", gpio.gpio);
        assert_eq!(
            gpio.strapping,
            [0, 2, 5, 12, 15].contains(&gpio.gpio),
            "GPIO{}",
            gpio.gpio
        );
        let adc1 = (32..=39).contains(&gpio.gpio);
        let adc2 = [0, 2, 4, 12, 13, 14, 15, 25, 26, 27].contains(&gpio.gpio);
        match &gpio.adc {
            Some(channel) if adc1 => assert!(channel.starts_with("ADC1_"), "GPIO{}", gpio.gpio),
            Some(channel) if adc2 => assert!(channel.starts_with("ADC2_"), "GPIO{}", gpio.gpio),
            Some(_) => panic!("GPIO{} has no ADC", gpio.gpio),
            None => assert!(!adc1 && !adc2, "GPIO{} has an ADC", gpio.gpio),
        }
    }
    let touch: Vec<(u8, u8)> = board
        .gpios
        .iter()
        .filter_map(|g| g.touch.map(|t| (t, g.gpio)))
        .collect();
    let mut touch = touch;
    touch.sort_unstable();
    // Touch channel 1 is GPIO0, which is not on the headers.
    assert_eq!(
        touch,
        [
            (0, 4),
            (2, 2),
            (3, 15),
            (4, 13),
            (5, 12),
            (6, 14),
            (7, 27),
            (8, 33),
            (9, 32)
        ]
    );
    // Every source is official and cited, and every note names one.
    assert!(board.sources.len() >= 4);
    const OFFICIAL: [&str; 4] = [
        "https://docs.espressif.com/",
        "https://github.com/espressif/",
        "https://espressif.github.io/",
        "https://arduino.github.io/arduino-cli/",
    ];
    for source in &board.sources {
        assert!(
            OFFICIAL.iter().any(|host| source.url.starts_with(host)),
            "{}",
            source.url
        );
    }
    let firmware_notes = [&board.firmware.arduino.note, &board.firmware.esp_idf.note];
    for note in board.notes.iter().chain(firmware_notes) {
        assert!(
            board.sources.iter().any(|s| note.contains(&s.id)),
            "the note `{note}` cites no source"
        );
    }
    assert!(
        board
            .review
            .unverified
            .contains("Check it against the physical board")
    );
}
