use super::{read_regular, require_directory, MAX_PAYLOAD_BYTES, MAX_PAYLOAD_FILE_BYTES};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            len: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

fn stamp(path: &Path) -> Result<Stamp, String> {
    path.symlink_metadata()
        .map(Stamp::from)
        .map_err(|e| format!("检查补丁输入失败 {}: {e}", path.display()))
}

fn scratch(var: &Path) -> Result<File, String> {
    require_directory(var)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).mode(0o600);
    if let Ok(file) = options.custom_flags(libc::O_TMPFILE).open(var) {
        return Ok(file);
    }
    let path = var.join(format!(".patch-{}", crate::random_token()?));
    let file = options
        .custom_flags(libc::O_NOFOLLOW)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("创建补丁暂存失败: {e}"))?;
    fs::remove_file(path).map_err(|e| format!("解除补丁暂存路径失败: {e}"))?;
    Ok(file)
}

pub(super) struct VerifiedPayload {
    var: PathBuf,
    inputs: BTreeMap<PathBuf, Stamp>,
    decoded: BTreeMap<String, (u64, usize)>,
    file: Option<File>,
    size: u64,
    sealed: Option<Stamp>,
}

impl VerifiedPayload {
    pub(super) fn new(var: &Path) -> Self {
        Self {
            var: var.to_owned(),
            inputs: BTreeMap::new(),
            decoded: BTreeMap::new(),
            file: None,
            size: 0,
            sealed: None,
        }
    }

    fn cache_stamp(&self) -> Result<Option<Stamp>, String> {
        self.file
            .as_ref()
            .map(|f| f.metadata().map(Stamp::from))
            .transpose()
            .map_err(|e| e.to_string())
    }

    pub(super) fn seal(&mut self) -> Result<(), String> {
        self.sealed = self.cache_stamp()?;
        self.recheck()
    }

    pub(super) fn recheck(&self) -> Result<(), String> {
        for (path, original) in &self.inputs {
            if stamp(path)? != *original {
                return Err(format!("安装期间补丁输入发生变化: {}", path.display()));
            }
        }
        if self.cache_stamp()? != self.sealed {
            return Err("已验证的补丁暂存发生变化".into());
        }
        Ok(())
    }

    fn store(&mut self, digest: &str, bytes: &[u8]) -> Result<(), String> {
        let end = self.size + bytes.len() as u64;
        if end > MAX_PAYLOAD_BYTES as u64 {
            return Err("base-path 补丁载荷总大小超过限制".into());
        }
        if self.file.is_none() {
            self.file = Some(scratch(&self.var)?);
        }
        self.file
            .as_ref()
            .unwrap()
            .write_all_at(bytes, self.size)
            .map_err(|e| format!("写入补丁暂存失败: {e}"))?;
        self.decoded
            .insert(digest.to_owned(), (self.size, bytes.len()));
        self.size = end;
        Ok(())
    }

    fn read(&self, digest: &str) -> Result<Vec<u8>, String> {
        let &(offset, len) = self.decoded.get(digest).ok_or("补丁暂存缺少已验证对象")?;
        let mut data = vec![0; len];
        self.file
            .as_ref()
            .ok_or("补丁暂存缺失")?
            .read_exact_at(&mut data, offset)
            .map_err(|e| format!("读取补丁暂存失败: {e}"))?;
        Ok(data)
    }

    #[cfg(test)]
    pub(super) fn damage_cache(&self) {
        let file = self.file.as_ref().unwrap();
        assert_eq!(file.metadata().unwrap().nlink(), 0);
        file.write_all_at(b"!", 0).unwrap();
    }
}

pub(super) enum Pass<'a> {
    Stored,
    Full,
    Verify(&'a mut VerifiedPayload),
    Publish(&'a mut VerifiedPayload, BTreeSet<&'a str>),
    Reuse(&'a VerifiedPayload),
}

impl<'a> Pass<'a> {
    pub(super) fn publish(
        cache: &'a mut VerifiedPayload,
        files: &'a [super::ManifestFile],
    ) -> Self {
        let mut seen = BTreeSet::new();
        let repeated = files
            .iter()
            .filter(|file| file.path.starts_with("console/") && file.path.ends_with(".gz"))
            .map(|file| file.sha256.as_str())
            .filter(|digest| !seen.insert(*digest))
            .collect();
        Self::Publish(cache, repeated)
    }

    pub(super) fn track(&mut self, path: &Path) -> Result<(), String> {
        if let Self::Verify(cache) | Self::Publish(cache, _) = self {
            if !cache.inputs.contains_key(path) {
                cache.inputs.insert(path.to_owned(), stamp(path)?);
            }
        }
        Ok(())
    }

    pub(super) fn decode(
        &mut self,
        objects: &Path,
        digest: &str,
        gzip: &str,
    ) -> Result<Vec<u8>, String> {
        match self {
            Self::Reuse(cache) => return cache.read(digest),
            Self::Verify(cache) | Self::Publish(cache, _) if cache.decoded.contains_key(digest) => {
                return cache.read(digest)
            }
            _ => {}
        }
        let path = objects.join(digest);
        self.track(&path)?;
        let bytes = read_regular(&path, MAX_PAYLOAD_FILE_BYTES)?;
        if super::sha256(&bytes) != digest {
            return Err(format!("base-path 补丁文件哈希不匹配: {gzip}"));
        }
        #[cfg(test)]
        super::INFLATIONS.set(super::INFLATIONS.get() + 1);
        let mut decoder = flate2::bufread::GzDecoder::new(bytes.as_slice());
        let mut decoded = Vec::new();
        decoder
            .by_ref()
            .take(MAX_PAYLOAD_FILE_BYTES as u64 + 1)
            .read_to_end(&mut decoded)
            .map_err(|e| format!("无法还原 {gzip}: {e}"))?;
        if decoded.len() > MAX_PAYLOAD_FILE_BYTES || !decoder.into_inner().is_empty() {
            return Err(format!("压缩载荷超限或含尾随数据: {gzip}"));
        }
        match self {
            Self::Verify(cache) => cache.store(digest, &decoded)?,
            Self::Publish(cache, repeated) if repeated.contains(digest) => {
                cache.store(digest, &decoded)?
            }
            _ => {}
        }
        Ok(decoded)
    }
}
