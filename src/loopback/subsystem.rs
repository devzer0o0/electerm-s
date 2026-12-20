//! Minimal v3 peer exposing exactly one download and one exclusive upload.
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, Status, StatusCode,
};
use std::{fs, io::Write, path::PathBuf};
type Reply<T> = Result<T, StatusCode>;

pub(super) struct Files {
    root: PathBuf,
    listed: bool,
    upload: Option<fs::File>,
}

impl Files {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            listed: false,
            upload: None,
        }
    }

    fn attrs(&self, name: &str) -> Reply<FileAttributes> {
        if !matches!(name, "proof.txt" | "test-upload.txt") {
            return Err(StatusCode::NoSuchFile);
        }
        fs::metadata(self.root.join(name))
            .map(|m| FileAttributes::from(&m))
            .map_err(|_| StatusCode::NoSuchFile)
    }
}

fn success(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: String) -> Reply<Name> {
        let path = match path.as_str() {
            "." | "/" => "/",
            "/proof.txt" => "/proof.txt",
            _ => return Err(StatusCode::NoSuchFile),
        };
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Reply<Attrs> {
        Ok(Attrs {
            id,
            attrs: self.attrs(path.trim_start_matches('/'))?,
        })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Reply<Attrs> {
        self.stat(id, path).await
    }

    async fn opendir(&mut self, id: u32, path: String) -> Reply<Handle> {
        if path != "/" {
            return Err(StatusCode::NoSuchFile);
        }
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, _: SftpHandle) -> Reply<Name> {
        if self.listed {
            return Err(StatusCode::Eof);
        }
        self.listed = true;
        let mut files = vec![File::new("proof.txt", self.attrs("proof.txt")?)];
        if let Ok(attrs) = self.attrs("test-upload.txt") {
            files.push(File::new("test-upload.txt", attrs));
        }
        Ok(Name { id, files })
    }

    async fn open(
        &mut self,
        id: u32,
        path: String,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Reply<Handle> {
        match path.as_str() {
            "/proof.txt" if flags.contains(OpenFlags::READ) => (),
            "/test-upload.txt"
                if flags.contains(OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE) =>
            {
                self.upload = Some(
                    fs::File::create_new(self.root.join("test-upload.txt"))
                        .map_err(|_| StatusCode::Failure)?,
                );
            }
            _ => return Err(StatusCode::PermissionDenied),
        }
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Reply<Data> {
        if handle.as_bytes() != b"/proof.txt" {
            return Err(StatusCode::PermissionDenied);
        }
        let bytes = fs::read(self.root.join("proof.txt")).map_err(|_| StatusCode::Failure)?;
        if offset >= bytes.len() as u64 {
            return Err(StatusCode::Eof);
        }
        let start = offset as usize;
        Ok(Data {
            id,
            data: bytes[start..(start + len as usize).min(bytes.len())].to_vec(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Reply<Status> {
        if handle.as_bytes() != b"/test-upload.txt" || offset != 0 {
            return Err(StatusCode::PermissionDenied);
        }
        self.upload
            .as_mut()
            .ok_or(StatusCode::Failure)?
            .write_all(&data)
            .map_err(|_| StatusCode::Failure)?;
        Ok(success(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Reply<Status> {
        if handle.as_bytes() == b"/test-upload.txt" {
            self.upload = None;
        }
        Ok(success(id))
    }
}
