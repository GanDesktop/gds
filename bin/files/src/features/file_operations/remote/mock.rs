//! In-memory mock remote server for deterministic unit testing of SFTP/SMB move, copy, merge,
//! conflict resolution, and failure-injection safety boundaries.

use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gds::service::remote::{Address, EntryKind};

use super::Error;

#[derive(Clone, Debug)]
pub(crate) enum MockNode {
    File { data: Vec<u8>, modified: SystemTime },
    Dir { modified: SystemTime },
    Symlink { modified: SystemTime },
}

#[derive(Default)]
struct ServerState {
    nodes: BTreeMap<String, MockNode>,
    fail_remove_paths: Vec<String>,
    fail_rename_targets: Vec<String>,
    rename_calls: Vec<(String, String, bool)>,
    write_calls: usize,
}

#[derive(Clone, Default)]
pub(crate) struct MockServer(Arc<Mutex<ServerState>>);

impl MockServer {
    pub(crate) fn new() -> Self {
        let server = Self::default();
        server.mkdir_all("/");
        server
    }

    pub(crate) fn mkdir_all(&self, path: &str) {
        let mut state = self.0.lock().expect("mock lock");
        let norm = normalize_path(path);
        let mut acc = String::new();
        state.nodes.entry("/".to_owned()).or_insert(MockNode::Dir {
            modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        });
        for segment in norm.trim_matches('/').split('/').filter(|s| !s.is_empty()) {
            acc.push('/');
            acc.push_str(segment);
            state.nodes.entry(acc.clone()).or_insert(MockNode::Dir {
                modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            });
        }
    }

    pub(crate) fn write_file(&self, path: &str, data: &[u8], mtime_secs: u64) {
        let norm = normalize_path(path);
        if let Some(parent) = parent_path(&norm) {
            self.mkdir_all(&parent);
        }
        let mut state = self.0.lock().expect("mock lock");
        state.nodes.insert(
            norm,
            MockNode::File {
                data: data.to_vec(),
                modified: UNIX_EPOCH + Duration::from_secs(mtime_secs),
            },
        );
    }

    pub(crate) fn write_symlink(&self, path: &str, _target: &str) {
        let norm = normalize_path(path);
        if let Some(parent) = parent_path(&norm) {
            self.mkdir_all(&parent);
        }
        let mut state = self.0.lock().expect("mock lock");
        state.nodes.insert(
            norm,
            MockNode::Symlink {
                modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            },
        );
    }

    pub(crate) fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let state = self.0.lock().expect("mock lock");
        match state.nodes.get(&normalize_path(path)) {
            Some(MockNode::File { data, .. }) => Some(data.clone()),
            _ => None,
        }
    }

    pub(crate) fn exists(&self, path: &str) -> bool {
        let state = self.0.lock().expect("mock lock");
        state.nodes.contains_key(&normalize_path(path))
    }

    pub(crate) fn fail_remove_on(&self, path: &str) {
        self.0
            .lock()
            .expect("mock lock")
            .fail_remove_paths
            .push(normalize_path(path));
    }

    pub(crate) fn rename_calls(&self) -> Vec<(String, String, bool)> {
        self.0.lock().expect("mock lock").rename_calls.clone()
    }

    pub(crate) fn write_calls(&self) -> usize {
        self.0.lock().expect("mock lock").write_calls
    }

    pub(super) fn stat(
        &self,
        path: &str,
    ) -> Result<(EntryKind, Option<u64>, Option<SystemTime>), Error> {
        let state = self.0.lock().expect("mock lock");
        let node = state.nodes.get(&normalize_path(path)).ok_or_else(|| {
            Error::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {path}"),
            ))
        })?;
        Ok(node_meta(node))
    }

    pub(super) fn list(
        &self,
        address: &Address,
    ) -> Result<Vec<(Address, String, EntryKind, Option<u64>, Option<SystemTime>)>, Error> {
        let state = self.0.lock().expect("mock lock");
        let dir = normalize_path(&address.path());
        match state.nodes.get(&dir) {
            Some(MockNode::Dir { .. }) => {}
            Some(_) => {
                return Err(Error::Io(io::Error::new(io::ErrorKind::NotADirectory, dir)));
            }
            None => {
                return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, dir)));
            }
        }
        let prefix = if dir == "/" {
            "/".to_owned()
        } else {
            format!("{dir}/")
        };
        let mut entries = Vec::new();
        for (path, node) in &state.nodes {
            if let Some(rest) = path.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                let (kind, size, modified) = node_meta(node);
                let child_addr = address.child(rest)?;
                entries.push((child_addr, rest.to_owned(), kind, size, modified));
            }
        }
        Ok(entries)
    }

    pub(super) fn mkdir(&self, path: &str) -> Result<(), Error> {
        let norm = normalize_path(path);
        let mut state = self.0.lock().expect("mock lock");
        if state.nodes.contains_key(&norm) {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                norm,
            )));
        }
        let parent = parent_path(&norm).unwrap_or_else(|| "/".to_owned());
        if !matches!(state.nodes.get(&parent), Some(MockNode::Dir { .. })) {
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, parent)));
        }
        state.nodes.insert(
            norm,
            MockNode::Dir {
                modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            },
        );
        Ok(())
    }

    pub(super) fn remove(&self, path: &str, kind: EntryKind) -> Result<(), Error> {
        let norm = normalize_path(path);
        let mut state = self.0.lock().expect("mock lock");
        if state.fail_remove_paths.contains(&norm) {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("injected remove failure on {norm}"),
            )));
        }
        let Some(existing) = state.nodes.get(&norm) else {
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, norm)));
        };
        if kind == EntryKind::Directory {
            if !matches!(existing, MockNode::Dir { .. }) {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    norm,
                )));
            }
            let prefix = format!("{norm}/");
            if state.nodes.keys().any(|k| k.starts_with(&prefix)) {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::DirectoryNotEmpty,
                    norm,
                )));
            }
        }
        state.nodes.remove(&norm);
        Ok(())
    }

    pub(super) fn rename(&self, from: &Address, to: &Address, replace: bool) -> Result<(), Error> {
        if !from.same_rename_scope(to) {
            return Err(Error::Remote(gds::service::remote::Error::Unsupported(
                "rename across different scopes or SMB shares",
            )));
        }
        let src = normalize_path(&from.path());
        let dst = normalize_path(&to.path());
        let mut state = self.0.lock().expect("mock lock");
        state.rename_calls.push((src.clone(), dst.clone(), replace));
        if state.fail_rename_targets.contains(&dst) {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("injected rename failure on {dst}"),
            )));
        }
        if !state.nodes.contains_key(&src) {
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, src)));
        }
        if let Some(existing) = state.nodes.get(&dst) {
            if !replace {
                return Err(Error::Io(io::Error::new(io::ErrorKind::AlreadyExists, dst)));
            }
            if matches!(existing, MockNode::Dir { .. }) {
                return Err(Error::Remote(gds::service::remote::Error::Unsupported(
                    "cannot replace an existing remote directory with a file",
                )));
            }
        }
        let src_prefix = format!("{src}/");
        let moved: Vec<(String, MockNode)> = state
            .nodes
            .keys()
            .filter(|k| *k == &src || k.starts_with(&src_prefix))
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|key| {
                let node = state.nodes.remove(&key)?;
                let next_key = if key == src {
                    dst.clone()
                } else {
                    format!("{dst}{}", &key[src.len()..])
                };
                Some((next_key, node))
            })
            .collect();
        for (key, node) in moved {
            state.nodes.insert(key, node);
        }
        Ok(())
    }

    pub(super) fn create_new_writer(&self, path: &str) -> Result<MockWriter, Error> {
        let norm = normalize_path(path);
        let mut state = self.0.lock().expect("mock lock");
        if state.nodes.contains_key(&norm) {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                norm,
            )));
        }
        let parent = parent_path(&norm).unwrap_or_else(|| "/".to_owned());
        if !matches!(state.nodes.get(&parent), Some(MockNode::Dir { .. })) {
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, parent)));
        }
        state.write_calls += 1;
        state.nodes.insert(
            norm.clone(),
            MockNode::File {
                data: Vec::new(),
                modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            },
        );
        Ok(MockWriter {
            server: self.clone(),
            path: norm,
            buf: Vec::new(),
        })
    }

    pub(super) fn open_reader(&self, path: &str) -> Result<MockReader, Error> {
        let norm = normalize_path(path);
        let state = self.0.lock().expect("mock lock");
        match state.nodes.get(&norm) {
            Some(MockNode::File { data, .. }) => Ok(MockReader {
                data: data.clone(),
                pos: 0,
            }),
            Some(_) => Err(Error::Unsupported("symbolic links and special files")),
            None => Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, norm))),
        }
    }
}

pub(super) struct MockReader {
    data: Vec<u8>,
    pos: usize,
}

impl MockReader {
    pub(super) fn read(&mut self, buffer: &mut [u8]) -> usize {
        let remaining = &self.data[self.pos..];
        let count = remaining.len().min(buffer.len());
        buffer[..count].copy_from_slice(&remaining[..count]);
        self.pos += count;
        count
    }
}

pub(super) struct MockWriter {
    server: MockServer,
    path: String,
    buf: Vec<u8>,
}

impl MockWriter {
    pub(super) fn write_all(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub(super) fn close(self) {
        let mut state = self.server.0.lock().expect("mock lock");
        state.nodes.insert(
            self.path,
            MockNode::File {
                data: self.buf,
                modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            },
        );
    }
}

fn node_meta(node: &MockNode) -> (EntryKind, Option<u64>, Option<SystemTime>) {
    match node {
        MockNode::File { data, modified } => {
            (EntryKind::File, Some(data.len() as u64), Some(*modified))
        }
        MockNode::Dir { modified } => (EntryKind::Directory, None, Some(*modified)),
        MockNode::Symlink { modified, .. } => (EntryKind::SymbolicLink, None, Some(*modified)),
    }
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn parent_path(norm: &str) -> Option<String> {
    if norm == "/" {
        return None;
    }
    let idx = norm.rfind('/')?;
    if idx == 0 {
        Some("/".to_owned())
    } else {
        Some(norm[..idx].to_owned())
    }
}
