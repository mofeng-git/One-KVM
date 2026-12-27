use std::path::{Path, PathBuf};

use tracing::{debug, info};

use super::configfs::{create_dir, create_symlink, remove_dir, remove_file};
use super::function::GadgetFunction;
use crate::error::Result;

/// USB CDC ACM virtual serial port function.
///
/// The host sees a standard CDC ACM device (COMx on Windows, /dev/ttyACM* on
/// Linux). On the gadget side the kernel creates /dev/ttyGS<n>, which OneClip's
/// device-side peer uses to exchange clipboard protocol frames.
#[derive(Debug, Clone)]
pub struct AcmFunction {
    name: String,
}

impl AcmFunction {
    pub fn new(instance: u8) -> Self {
        Self {
            name: format!("acm.usb{instance}"),
        }
    }

    fn function_path(&self, gadget_path: &Path) -> PathBuf {
        gadget_path.join("functions").join(&self.name)
    }
}

impl GadgetFunction for AcmFunction {
    fn name(&self) -> &str {
        &self.name
    }

    fn create(&self, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        create_dir(&func_path)?;
        debug!("Created ACM function: {} at {}", self.name, func_path.display());
        Ok(())
    }

    fn link(&self, config_path: &Path, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        let link_path = config_path.join(&self.name);
        if !link_path.exists() {
            create_symlink(&func_path, &link_path)?;
            debug!("Linked ACM function {} to config", self.name);
        }
        Ok(())
    }

    fn unlink(&self, config_path: &Path) -> Result<()> {
        let link_path = config_path.join(&self.name);
        remove_file(&link_path)?;
        debug!("Unlinked ACM function {}", self.name);
        Ok(())
    }

    fn cleanup(&self, gadget_path: &Path) -> Result<()> {
        let func_path = self.function_path(gadget_path);
        if func_path.exists() {
            remove_dir(&func_path)?;
            info!("ACM function {} removed", self.name);
        }
        Ok(())
    }
}
