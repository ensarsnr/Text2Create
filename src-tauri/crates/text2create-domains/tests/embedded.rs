//! Tests of the `embedded` domain with the illustrative ESP32 fan controller:
//! the payload checks of each entity kind and every rule that spans records.

use serde_json::{Value, json};
use text2create_domains::registry;
use text2create_ir::Project;

const FIXTURE: &str = "tests/fixtures/esp32-fan-firmware.json";

fn text() -> String {
    String::from_utf8(std::fs::read(FIXTURE).unwrap()).unwrap()
}

fn fixture() -> Value {
    serde_json::from_str(&text()).unwrap()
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

fn entity(value: &mut Value, n: u32) -> &mut Value {
    let id = id(n);
    value["entities"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["id"] == id)
        .unwrap()
}

fn data(value: &mut Value, n: u32) -> &mut Value {
    &mut entity(value, n)["data"]
}

#[track_caller]
fn assert_error(change: impl FnOnce(&mut Value), expected: &[&str]) {
    let mut value = fixture();
    change(&mut value);
    let error = load(&value).expect_err("the change must be rejected");
    for part in expected {
        assert!(error.contains(part), "`{error}` does not contain `{part}`");
    }
}

#[track_caller]
fn assert_valid(change: impl FnOnce(&mut Value)) {
    let mut value = fixture();
    change(&mut value);
    if let Err(error) = load(&value) {
        panic!("the change must be accepted: {error}");
    }
}

/// Sets the signal at `index` of the firmware.
fn signal(index: usize, name: &str, pin: &str, mode: &str) -> impl FnOnce(&mut Value) {
    let signal = json!({ "name": name, "pin": pin, "mode": mode });
    move |value: &mut Value| data(value, FIRMWARE)["signals"][index] = signal
}

fn toolchain(toolchain: Value) -> impl FnOnce(&mut Value) {
    move |value: &mut Value| data(value, BUILD)["toolchain"] = toolchain
}

fn arduino(fqbn: &str) -> impl FnOnce(&mut Value) {
    toolchain(json!({ "arduino_cli": { "fqbn": fqbn, "platform_version": "4.0.0" } }))
}

fn reject(n: u32) -> impl FnOnce(&mut Value) {
    move |value: &mut Value| {
        entity(value, n)["status"] =
            json!({ "state": "rejected", "by": "prv_01a21c90-0000-7000-8000-000000000005" })
    }
}

const BOARD: u32 = 21;
const SENSOR: u32 = 22;
const NET_FAN: u32 = 45;
const NETS: std::ops::RangeInclusive<u32> = 41..=46;
const FIRMWARE: u32 = 51;
const BUILD: u32 = 52;
/// The signal on GPIO25, which drives the fan.
const FAN_SIGNAL: usize = 0;
/// The signal on GPIO34, which measures the light sensor.
const LIGHT_SIGNAL: usize = 3;

#[test]
fn the_esp32_example_is_valid_and_round_trips_byte_for_byte() {
    let project = Project::load(text().as_bytes(), &registry()).unwrap();
    assert_eq!(project.to_canonical_json(), text());
    let kinds: Vec<&str> = project
        .document()
        .entities
        .iter()
        .map(|e| e.kind.as_str())
        .filter(|k| k.starts_with("embedded."))
        .collect();
    assert_eq!(kinds, ["embedded.firmware", "embedded.build"]);
}

#[test]
fn an_unknown_toolchain_is_rejected() {
    assert_error(
        toolchain(json!({ "platformio": { "board": "esp32doit-devkit-v1" } })),
        &["unknown variant `platformio`, expected `arduino_cli` or `esp_idf`"],
    );
}

#[test]
fn an_unsupported_framework_and_toolchain_combination_is_rejected() {
    assert_error(
        toolchain(json!({ "esp_idf": { "target": "esp32", "version": "6.1.1" } })),
        &[
            "/entities/",
            "the framework `arduino` cannot be built with the toolchain `esp_idf`; \
             supported: arduino with arduino_cli, esp_idf with esp_idf",
        ],
    );
    // An ESP-IDF firmware with an ESP-IDF build is supported, but not with a sketch.
    assert_error(
        |v| {
            data(v, FIRMWARE)["framework"] = json!("esp_idf");
            toolchain(json!({ "esp_idf": { "target": "esp32", "version": "6.1.1" } }))(v);
        },
        &[
            "the sketch firmware/fan_controller/fan_controller.ino is only for the Arduino framework",
        ],
    );
    assert_valid(|v| {
        data(v, FIRMWARE)["framework"] = json!("esp_idf");
        data(v, FIRMWARE)["sources"] = json!([]);
        toolchain(json!({ "esp_idf": { "target": "esp32", "version": "6.1.1" } }))(v);
    });
}

#[test]
fn the_board_reference_must_be_an_existing_board() {
    // A missing record is caught by the core.
    assert_error(
        |v| data(v, FIRMWARE)["board"] = json!(id(99)),
        &["ent_01a21c90-0000-7000-8000-000000000099"],
    );
    assert_error(
        |v| data(v, FIRMWARE)["board"] = json!(id(SENSOR)),
        &[
            "/data/board",
            "expected an electronics.board, not a `electronics.component`",
        ],
    );
    // The nets are rejected with the board, so that the electronics rules
    // allow it.
    let reject_board = |v: &mut Value| {
        for net in NETS {
            reject(net)(v);
        }
        reject(BOARD)(v);
    };
    assert_error(reject_board, &["/data/board", "the board is rejected"]);
    // A rejected firmware is ignored, so its board may be rejected too.
    assert_valid(|v| {
        reject(BUILD)(v);
        reject(FIRMWARE)(v);
        reject_board(v);
    });
}

#[test]
fn the_build_must_reference_a_firmware() {
    assert_error(
        |v| data(v, BUILD)["firmware"] = json!(id(BOARD)),
        &[
            "/data/firmware",
            "expected an embedded.firmware, not a `electronics.board`",
        ],
    );
    assert_error(
        reject(FIRMWARE),
        &["/data/firmware", "the firmware is rejected"],
    );
}

#[test]
fn a_signal_on_a_pin_the_board_does_not_define_is_rejected() {
    assert_error(
        signal(FAN_SIGNAL, "FAN_PWM", "GPIO6", "pwm_out"),
        &[
            "/data/signals/0",
            "the board ESP32 DevKit V1 (DOIT, 30 pins) has no pin `GPIO6`; its pins: GPIO36,",
        ],
    );
    assert_error(
        signal(FAN_SIGNAL, "FAN_PWM", "3V3", "pwm_out"),
        &["the signal `FAN_PWM` needs a GPIO, but 3V3 is not one"],
    );
}

#[test]
fn a_signal_needs_a_pin_that_can_do_what_it_needs() {
    assert_error(
        signal(LIGHT_SIGNAL, "LIGHT_LEVEL", "GPIO34", "digital_out"),
        &[
            "the signal `LIGHT_LEVEL` (digital output) cannot use GPIO34 (D34), which can only be an input",
        ],
    );
    assert_error(
        signal(LIGHT_SIGNAL, "LIGHT_LEVEL", "GPIO23", "analog_in"),
        &["the signal `LIGHT_LEVEL` (analog input) cannot use GPIO23 (D23), which has no ADC"],
    );
    assert_error(
        signal(FAN_SIGNAL, "FAN_PWM", "GPIO27", "analog_out"),
        &["the signal `FAN_PWM` (analog output) cannot use GPIO27 (D27), which has no DAC"],
    );
}

#[test]
fn a_signal_must_match_the_component_it_is_wired_to() {
    // GPIO25 drives the fan driver's digital input; reading it cannot work.
    assert_error(
        signal(FAN_SIGNAL, "FAN_PWM", "GPIO25", "digital_in"),
        &[
            "the signal `FAN_PWM` (digital input) on GPIO25 (D25) does not match the pin `IN` \
             of Q1 (digital input) that the net `FAN` connects it to",
        ],
    );
    assert_error(
        signal(2, "I2C_SDA", "GPIO21", "i2c_scl"),
        &["the pin `SDA` of U2 (I2C data)"],
    );
    // A digital output on the same pin is compatible, and so is a signal on
    // a pin that is in no net.
    assert_valid(signal(FAN_SIGNAL, "FAN_PWM", "GPIO25", "digital_out"));
    assert_valid(signal(FAN_SIGNAL, "FAN_PWM", "GPIO26", "digital_in"));
    // A rejected net is ignored.
    assert_valid(|v| {
        reject(NET_FAN)(v);
        signal(FAN_SIGNAL, "FAN_PWM", "GPIO25", "digital_in")(v);
    });
}

#[test]
fn signals_are_named_sorted_and_use_distinct_pins() {
    assert_error(
        signal(FAN_SIGNAL, "FAN-PWM", "GPIO25", "pwm_out"),
        &[
            "/signals/0/name",
            "expected letters, digits, and underscores",
        ],
    );
    assert_error(
        signal(FAN_SIGNAL, "Z_FAN", "GPIO25", "pwm_out"),
        &["signals must be sorted by name and unique"],
    );
    assert_error(
        signal(1, "I2C_SCL", "GPIO25", "i2c_scl"),
        &[
            "/signals/1/pin",
            "the pin GPIO25 is already used by the signal `FAN_PWM`",
        ],
    );
}

#[test]
fn board_identifiers_are_well_formed_and_name_the_board() {
    assert_error(
        arduino("esp32:esp32"),
        &[
            "/toolchain/arduino_cli/fqbn",
            "expected VENDOR:ARCHITECTURE:BOARD_ID",
        ],
    );
    assert_error(
        arduino("esp32:esp32:esp32"),
        &[
            "the board ESP32 DevKit V1 (DOIT, 30 pins) is esp32:esp32:esp32doit-devkit-v1 in \
             Arduino CLI, not esp32:esp32:esp32",
        ],
    );
    assert_error(
        arduino("esp32:esp32:esp32doit-devkit-v1:PSRAM=enabled"),
        &[
            "the board option `PSRAM` is not known for ESP32 DevKit V1 (DOIT, 30 pins); known \
             options: DebugLevel, EraseFlash, FlashFreq, UploadSpeed",
        ],
    );
    assert_error(
        arduino("esp32:esp32:esp32doit-devkit-v1:FlashFreq=120"),
        &["the board option `FlashFreq` has no value `120`; its values: 40, 80"],
    );
    assert_valid(arduino(
        "esp32:esp32:esp32doit-devkit-v1:DebugLevel=info,UploadSpeed=115200",
    ));
    assert_error(
        toolchain(json!({ "arduino_cli": {
            "fqbn": "esp32:esp32:esp32doit-devkit-v1",
            "platform_version": "latest"
        } })),
        &[
            "/toolchain/arduino_cli/platform_version",
            "expected a version such as 4.0.0",
        ],
    );
    // ESP-IDF targets.
    let idf = |target: &str| {
        let target = target.to_owned();
        move |v: &mut Value| {
            data(v, FIRMWARE)["framework"] = json!("esp_idf");
            data(v, FIRMWARE)["sources"] = json!([]);
            data(v, BUILD)["toolchain"] =
                json!({ "esp_idf": { "target": target, "version": "6.1.1" } });
        }
    };
    assert_error(
        idf("esp32s3"),
        &[
            "/toolchain/esp_idf/target",
            "the ESP-IDF target of the board ESP32 DevKit V1 (DOIT, 30 pins) is esp32",
        ],
    );
    assert_error(idf("ESP32"), &["expected lowercase letters and digits"]);
}

#[test]
fn sources_are_sketches_or_source_files() {
    let document = "art_01a21c90-0000-7000-8000-000000000031";
    assert_error(
        |v| data(v, FIRMWARE)["sources"] = json!([document]),
        &[
            "the artifact docs/board-notes.md is a `core.document`, not an embedded.sketch or embedded.source",
        ],
    );
    assert_error(
        |v| v["artifacts"][1]["path"] = json!("firmware/fan_controller/main.cpp"),
        &["the sketch firmware/fan_controller/main.cpp is not an .ino file"],
    );
    assert_valid(|v| {
        v["artifacts"][1]["path"] = json!("firmware/fan_controller/main.cpp");
        v["artifacts"][1]["kind"] = json!("embedded.source");
    });
}

#[test]
fn unknown_fields_are_rejected() {
    assert_error(
        |v| data(v, FIRMWARE)["chip"] = json!("ESP32"),
        &["unknown field `chip`"],
    );
    assert_error(
        |v| data(v, BUILD)["toolchain"]["arduino_cli"]["port"] = json!("/dev/ttyUSB0"),
        &["unknown field `port`"],
    );
}
