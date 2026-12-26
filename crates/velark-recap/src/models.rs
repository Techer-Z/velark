//! The models that are known, and how to get one. Nothing is fetched unless `fetch` is called.
use crate::Error;
use ring::digest::{Context, SHA256};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    process::Command,
};

pub struct ModelFile {
    pub name: &'static str,
    /// The official source, at a fixed revision.
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

pub struct ModelSpec {
    pub name: &'static str,
    pub about: &'static str,
    pub licence: &'static str,
    /// The weights first: their name tells which model a folder holds.
    pub files: [ModelFile; 2],
}

const LICENCE: &str = "Whisper by OpenAI: code and weights MIT, the model card says Apache-2.0";

const TOKENS_EN: ModelFile = ModelFile {
    name: "tokenizer.json",
    url: "https://huggingface.co/openai/whisper-tiny.en/resolve/87c7102498dcde7456f24cfd30239ca606ed9063/tokenizer.json",
    bytes: 2_405_679,
    sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0",
};

/// The first is the one to take.
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        name: "tiny.en",
        about: "English, small and quick",
        licence: LICENCE,
        files: [
            ModelFile {
                name: "model-tiny-en.safetensors",
                url: "https://huggingface.co/openai/whisper-tiny.en/resolve/87c7102498dcde7456f24cfd30239ca606ed9063/model.safetensors",
                bytes: 151_060_136,
                sha256: "db59695928ded6043adaef491a53ef4e12da9611184d77c53baa691a60b958ad",
            },
            TOKENS_EN,
        ],
    },
    ModelSpec {
        name: "base.en",
        about: "English, makes fewer mistakes, about twice the work and memory",
        licence: LICENCE,
        files: [
            ModelFile {
                name: "model-base-en.safetensors",
                url: "https://huggingface.co/openai/whisper-base.en/resolve/911407f4214e0e1d82085af863093ec0b66f9cd6/model.safetensors",
                bytes: 290_401_888,
                sha256: "d4dd5542fd6a1d35639e21384238f3bfe6c557c849d392b5905d33ee29e71db5",
            },
            TOKENS_EN,
        ],
    },
    ModelSpec {
        name: "tiny",
        about: "many languages, small, poorer in English",
        licence: LICENCE,
        files: [
            ModelFile {
                name: "model-tiny.safetensors",
                url: "https://huggingface.co/openai/whisper-tiny/resolve/169d4a4341b33bc18d8881c4b69c2e104e1cc0af/model.safetensors",
                bytes: 151_061_672,
                sha256: "7ebd0e69e78190ffe1438491fa05cc1f5c1aa3a4c4db3bc1723adbb551ea2395",
            },
            ModelFile {
                name: "tokenizer.json",
                url: "https://huggingface.co/openai/whisper-tiny/resolve/169d4a4341b33bc18d8881c4b69c2e104e1cc0af/tokenizer.json",
                bytes: 2_480_466,
                sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
            },
        ],
    },
];

/// The bytes of a file, if it is the one that is pinned.
pub(crate) fn verified(folder: &Path, file: &ModelFile) -> Result<Vec<u8>, Error> {
    let wrong = |why: &str| Error(format!("{}: {why}", file.name));
    let mut open = File::open(folder.join(file.name)).map_err(|e| wrong(&e.to_string()))?;
    let mut bytes = Vec::with_capacity(file.bytes as usize);
    let read = (&mut open).take(file.bytes + 1).read_to_end(&mut bytes);
    read.map_err(|e| wrong(&e.to_string()))?;
    let mut hash = Context::new(&SHA256);
    hash.update(&bytes);
    let hash: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if bytes.len() as u64 != file.bytes || hash != file.sha256 {
        return Err(wrong("not the file that is expected"));
    }
    Ok(bytes)
}

/// Downloads a model into `folder`, with the `curl` that Windows, macOS and Linux bring
/// along. Ask the user first: show them `about`, `licence`, and the files with their size.
/// Takes as long as the download.
pub fn fetch(spec: &ModelSpec, folder: &Path) -> Result<(), Error> {
    fs::create_dir_all(folder).map_err(|e| Error(e.to_string()))?;
    for file in &spec.files {
        if verified(folder, file).is_ok() {
            continue;
        }
        let part = folder.join(format!("{}.part", file.name));
        let status = Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--location"])
            .args([
                "--proto",
                "=https",
                "--max-filesize",
                &file.bytes.to_string(),
            ])
            .arg("--output")
            .arg(&part)
            .arg(file.url)
            .status()
            .map_err(|e| Error(format!("curl could not be started: {e}")))?;
        if !status.success() {
            let _ = fs::remove_file(&part);
            return Err(Error(format!("{}: the download failed", file.name)));
        }
        fs::rename(&part, folder.join(file.name)).map_err(|e| Error(e.to_string()))?;
        verified(folder, file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_file_is_refused() {
        let folder = std::env::temp_dir().join(format!("velark-recap-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = ModelFile {
            name: "abc",
            url: "",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        fs::write(folder.join("abc"), "abc").unwrap();
        assert_eq!(verified(&folder, &file).unwrap(), b"abc");
        for wrong in ["abd", "abcd", ""] {
            fs::write(folder.join("abc"), wrong).unwrap();
            assert!(verified(&folder, &file).is_err());
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn every_model_says_where_it_is_from() {
        for spec in MODELS {
            for file in &spec.files {
                assert!(file.url.starts_with("https://huggingface.co/"));
                assert_eq!(file.sha256.len(), 64);
            }
        }
    }
}
