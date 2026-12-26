use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};

const JUST_WRITTEN: Duration = Duration::from_secs(2);

/// The file that this process runs, to notice that an update replaced it.
pub struct Program {
    path: PathBuf,
    version: (u64, SystemTime),
}

impl Program {
    pub fn running() -> Result<Self> {
        let path = std::env::current_exe().context("finding this program")?;
        let version = Self::version(&path)?;
        Ok(Self { path, version })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn version(path: &Path) -> Result<(u64, SystemTime)> {
        let metadata = std::fs::metadata(path)?;
        Ok((metadata.len(), metadata.modified()?))
    }

    /// False also in the middle of an update, while there is none or while it is still
    /// being written: half a program would only crash.
    pub fn is_replaced(&self) -> bool {
        let Ok(version) = Self::version(&self.path) else {
            return false;
        };
        let (_, modified) = version;
        let is_being_written = modified.elapsed().is_ok_and(|age| age < JUST_WRITTEN);
        version != self.version && !is_being_written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_replaced_once_the_new_one_is_complete() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("program");
        let write = |text: &str, age: Duration| {
            std::fs::write(&path, text).unwrap();
            let file = std::fs::File::options().append(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        write("old", Duration::from_secs(60));
        let program = Program {
            version: Program::version(&path).unwrap(),
            path: path.clone(),
        };
        assert!(!program.is_replaced());
        write("half of the new", Duration::ZERO);
        assert!(!program.is_replaced());
        write("all of the new one", Duration::from_secs(30));
        assert!(program.is_replaced());
        std::fs::remove_file(&path).unwrap();
        assert!(!program.is_replaced());
    }
}
