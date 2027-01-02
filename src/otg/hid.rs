use std::path::{Path, PathBuf};
use tracing::debug;

use super::configfs::{
    create_dir, create_symlink, remove_dir, remove_file, write_bytes, write_file,
    write_file_if_exists,
};
use super::function::GadgetFunction;
use super::report_desc::{
    CONSUMER_CONTROL, GAMEPAD, GAMEPAD_CONSUMER, KEYBOARD, KEYBOARD_WITH_LED, MOUSE_ABSOLUTE,
    MOUSE_RELATIVE,
};
use crate::error::Result;

/// Consumer control and the gamepad always occupy at most one f_hid instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerGamepadMode {
    Consumer,
    Gamepad,
    Shared,
}

impl ConsumerGamepadMode {
    pub fn from_enabled(consumer: bool, gamepad: bool) -> Option<Self> {
        match (consumer, gamepad) {
            (false, false) => None,
            (true, false) => Some(Self::Consumer),
            (false, true) => Some(Self::Gamepad),
            (true, true) => Some(Self::Shared),
        }
    }
}

#[derive(Debug, Clone)]
pub enum HidFunctionType {
    Keyboard,
    MouseRelative,
    MouseAbsolute,
    ConsumerGamepad(ConsumerGamepadMode),
}

impl HidFunctionType {
    pub fn protocol(&self) -> u8 {
        match self {
            HidFunctionType::Keyboard => 1,
            HidFunctionType::MouseRelative => 2,
            HidFunctionType::MouseAbsolute => 2,
            HidFunctionType::ConsumerGamepad(_) => 0,
        }
    }

    pub fn subclass(&self) -> u8 {
        match self {
            HidFunctionType::Keyboard => 1,
            HidFunctionType::MouseRelative => 1,
            HidFunctionType::MouseAbsolute => 0,
            HidFunctionType::ConsumerGamepad(_) => 0,
        }
    }

    pub fn report_length(&self, _keyboard_leds: bool) -> u8 {
        match self {
            // f_hid uses report_length as the endpoint's maximum packet size.
            // Keep 8-byte boot reports short to avoid duplicate keys on AMI Aptio.
            HidFunctionType::Keyboard => 16,
            HidFunctionType::MouseRelative => 4,
            HidFunctionType::MouseAbsolute => 6,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Consumer) => 2,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Gamepad) => 10,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Shared) => 11,
        }
    }

    pub fn report_desc(&self, keyboard_leds: bool) -> &'static [u8] {
        match self {
            HidFunctionType::Keyboard => {
                if keyboard_leds {
                    KEYBOARD_WITH_LED
                } else {
                    KEYBOARD
                }
            }
            HidFunctionType::MouseRelative => MOUSE_RELATIVE,
            HidFunctionType::MouseAbsolute => MOUSE_ABSOLUTE,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Consumer) => CONSUMER_CONTROL,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Gamepad) => GAMEPAD,
            HidFunctionType::ConsumerGamepad(ConsumerGamepadMode::Shared) => &GAMEPAD_CONSUMER,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HidFunction {
    instance: u8,
    func_type: HidFunctionType,
    name: String,
    keyboard_leds: bool,
}

impl HidFunction {
    pub fn keyboard(instance: u8, keyboard_leds: bool) -> Self {
        Self {
            instance,
            func_type: HidFunctionType::Keyboard,
            name: format!("hid.usb{}", instance),
            keyboard_leds,
        }
    }

    pub fn mouse_relative(instance: u8) -> Self {
        Self {
            instance,
            func_type: HidFunctionType::MouseRelative,
            name: format!("hid.usb{}", instance),
            keyboard_leds: false,
        }
    }

    pub fn mouse_absolute(instance: u8) -> Self {
        Self {
            instance,
            func_type: HidFunctionType::MouseAbsolute,
            name: format!("hid.usb{}", instance),
            keyboard_leds: false,
        }
    }

    pub fn consumer_gamepad(instance: u8, mode: ConsumerGamepadMode) -> Self {
        Self {
            instance,
            func_type: HidFunctionType::ConsumerGamepad(mode),
            name: format!("hid.usb{}", instance),
            keyboard_leds: false,
        }
    }

    fn function_path(&self, gadget_path: &Path) -> PathBuf {
        gadget_path.join("functions").join(self.name())
    }

    pub fn device_path(&self) -> PathBuf {
        PathBuf::from(format!("/dev/hidg{}", self.instance))
    }
}

impl GadgetFunction for HidFunction {
    fn name(&self) -> &str {
        &self.name
    }

    fn create(&self, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        create_dir(&func_path)?;

        write_file(
            &func_path.join("protocol"),
            &self.func_type.protocol().to_string(),
        )?;
        write_file(
            &func_path.join("subclass"),
            &self.func_type.subclass().to_string(),
        )?;
        write_file(
            &func_path.join("report_length"),
            &self.func_type.report_length(self.keyboard_leds).to_string(),
        )?;

        write_bytes(
            &func_path.join("report_desc"),
            self.func_type.report_desc(self.keyboard_leds),
        )?;

        // Supported by the PiKVM HID kernel patch. Older kernels simply do
        // not expose this ConfigFS attribute.
        let _ = write_file_if_exists(&func_path.join("wakeup_on_write"), "1")?;

        debug!(
            "Created HID function: {} at {}",
            self.name(),
            func_path.display()
        );
        Ok(())
    }

    fn link(&self, config_path: &Path, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        let link_path = config_path.join(self.name());

        if !link_path.exists() {
            create_symlink(&func_path, &link_path)?;
            debug!("Linked HID function {} to config", self.name());
        }

        Ok(())
    }

    fn unlink(&self, config_path: &Path) -> Result<()> {
        let link_path = config_path.join(self.name());
        remove_file(&link_path)?;
        debug!("Unlinked HID function {}", self.name());
        Ok(())
    }

    fn cleanup(&self, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        remove_dir(&func_path)?;
        debug!("Cleaned up HID function {}", self.name());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_reports_use_short_packets_with_or_without_leds() {
        let report = crate::hid::types::KeyboardReport::default().to_bytes();
        assert_eq!(report.len(), 8);
        for leds in [false, true] {
            let gadget = tempfile::tempdir().unwrap();
            let keyboard = HidFunction::keyboard(0, leds);
            keyboard.create(gadget.path()).unwrap();
            let path = keyboard.function_path(gadget.path()).join("report_length");
            let max_packet = std::fs::read_to_string(path).unwrap();
            let max_packet = max_packet.trim().parse::<usize>().unwrap();
            assert!(report.len() < max_packet);
            assert_eq!(max_packet, 16);
        }
    }

    #[test]
    fn shared_interface_keeps_both_collections_and_fits_the_biggest_report() {
        let gadget = tempfile::tempdir().unwrap();
        let function = HidFunction::consumer_gamepad(3, ConsumerGamepadMode::Shared);
        function.create(gadget.path()).unwrap();
        let path = function.function_path(gadget.path());
        assert_eq!(
            std::fs::read_to_string(path.join("report_length"))
                .unwrap()
                .trim(),
            "11"
        );
        let descriptor = std::fs::read(path.join("report_desc")).unwrap();
        let (consumer, gamepad) = descriptor.split_at(CONSUMER_CONTROL.len() + 2);
        assert_eq!(&consumer[..8], &[5, 12, 9, 1, 0xa1, 1, 0x85, 1]);
        assert_eq!(&gamepad[..8], &[5, 1, 9, 5, 0xa1, 1, 0x85, 2]);
        assert_eq!(&consumer[8..], &CONSUMER_CONTROL[6..]);
        assert_eq!(&gamepad[8..], &GAMEPAD[6..]);
    }

    #[test]
    fn test_hid_function_types() {
        assert_eq!(HidFunctionType::MouseRelative.report_length(false), 4);
        assert_eq!(HidFunctionType::MouseAbsolute.report_length(false), 6);
    }

    #[test]
    fn test_hid_function_names() {
        let kb = HidFunction::keyboard(0, false);
        assert_eq!(kb.name(), "hid.usb0");
        assert_eq!(kb.device_path(), PathBuf::from("/dev/hidg0"));

        let mouse = HidFunction::mouse_relative(1);
        assert_eq!(mouse.name(), "hid.usb1");
    }
}
