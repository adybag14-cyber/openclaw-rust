//! Signed-device, personal-only authoring. Never create an archive file,
//! extract paths, install code, invoke tools or activate a session.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rawzip::{CompressionMethod, ZipArchive};

const HOUR: u64 = 3_600_000;
const MAX_CHUNK: usize = 256 * 1024;
const MAX_ARCHIVE: usize = 512 * 1024;
const MAX_ACTIVE: usize = 32;
const MAX_RECEIPTS: usize = 64;

#[derive(Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stage {
    slug: String,
    sha256: String,
    size_bytes: usize,
    expires_at: u64,
    data: String,
    skill_id: Option<String>,
}

#[derive(Default, Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(transparent)]
pub(in crate::gateway::local_profiles) struct Uploads(BTreeMap<String, Stage>);

impl Uploads {
    pub(in crate::gateway::local_profiles) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn active(&self) -> usize {
        self.0.values().filter(|u| u.skill_id.is_none()).count()
    }
    fn reserved(&self) -> usize {
        self.0
            .values()
            .filter(|u| u.skill_id.is_none())
            .map(|u| u.size_bytes)
            .sum()
    }
    pub(in crate::gateway::local_profiles) fn valid(&self) -> bool {
        self.0.len() <= MAX_RECEIPTS
            && self.active() <= MAX_ACTIVE / 2
            && self.0.iter().all(|(id, s)| {
                valid_id(id)
                    && valid_slug(&s.slug)
                    && hex(&s.sha256)
                    && (1..=MAX_ARCHIVE).contains(&s.size_bytes)
                    && s.expires_at > 0
                    && match &s.skill_id {
                        Some(id) => valid_id(id) && s.data.is_empty(),
                        None => {
                            s.data.len() <= s.size_bytes.div_ceil(3) * 4
                                && STANDARD
                                    .decode(&s.data)
                                    .is_ok_and(|v| v.len() <= s.size_bytes)
                        }
                    }
            })
            && self.reserved() <= MAX_ARCHIVE
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(in crate::gateway::local_profiles) enum Input {
    Begin {
        slug: String,
        size_bytes: usize,
        sha256: String,
    },
    Chunk {
        upload_id: String,
        offset: usize,
        data: String,
    },
    Commit {
        upload_id: String,
    },
}

impl Input {
    pub(in crate::gateway::local_profiles) fn parse(params: &Value) -> Checked<Self> {
        serde_json::from_value(params.clone()).map_err(|_| invalid())
    }
}
fn progress(id: &str, offset: usize) -> Value {
    json!({"uploadId":id,"offset":offset,"maxChunkBytes":MAX_CHUNK})
}

pub(in crate::gateway::local_profiles) fn upload(
    disk: &mut Disk,
    id: &str,
    actor: &Principal,
    input: Input,
) -> Checked<Value> {
    if !(actor.writer || actor.admin) {
        return Err(invalid());
    }
    let now = now_ms();
    // All changes, including the save and replay pointer, are committed
    // together by Store::execute's compare-and-replace transaction.
    for p in disk.profiles.values_mut() {
        p.uploads.0.retain(|_, stage| stage.expires_at > now);
    }
    let active: usize = disk.profiles.values().map(|p| p.uploads.active()).sum();
    let reserved: usize = disk.profiles.values().map(|p| p.uploads.reserved()).sum();
    let profile = disk.profiles.get_mut(id).ok_or_else(unavailable)?;
    match input {
        Input::Begin {
            slug,
            size_bytes,
            sha256,
        } => {
            if !valid_slug(&slug) || !(1..=MAX_ARCHIVE).contains(&size_bytes) || !hex(&sha256) {
                return Err(invalid());
            }
            let uploads = &mut profile.uploads;
            if active >= MAX_ACTIVE
                || uploads.active() >= MAX_ACTIVE / 2
                || uploads.0.len() >= MAX_RECEIPTS
                || uploads.reserved() + size_bytes > MAX_ARCHIVE
                || reserved + size_bytes > 2 * MAX_ARCHIVE
            {
                return Err(RpcDispatchOutcome::bad_request(
                    "personal upload limit reached",
                ));
            }
            let upload_id = new_id()?;
            if uploads.0.contains_key(&upload_id) {
                return Err(unavailable());
            }
            uploads.0.insert(
                upload_id.clone(),
                Stage {
                    slug,
                    sha256,
                    size_bytes,
                    expires_at: now + HOUR,
                    data: String::new(),
                    skill_id: None,
                },
            );
            Ok(progress(&upload_id, 0))
        }
        Input::Chunk {
            upload_id,
            offset,
            data,
        } => {
            let stage = profile.uploads.0.get_mut(&upload_id).ok_or_else(missing)?;
            if stage.skill_id.is_some() || data.is_empty() || data.len() > MAX_CHUNK.div_ceil(3) * 4
            {
                return Err(invalid());
            }
            let bytes = STANDARD.decode(&data).map_err(|_| invalid())?;
            if bytes.is_empty() || bytes.len() > MAX_CHUNK || STANDARD.encode(&bytes) != data {
                return Err(invalid());
            }
            let mut current = STANDARD.decode(&stage.data).map_err(|_| unavailable())?;
            if current.len() != offset || current.len() + bytes.len() > stage.size_bytes {
                return Err(RpcDispatchOutcome::bad_request(
                    "upload offset or size conflict",
                ));
            }
            current.extend_from_slice(&bytes);
            stage.data = STANDARD.encode(&current);
            Ok(progress(&upload_id, current.len()))
        }
        Input::Commit { upload_id } => {
            let stage = profile.uploads.0.get(&upload_id).ok_or_else(missing)?;
            if let Some(skill_id) = &stage.skill_id {
                let owner = Owner {
                    id,
                    label: profile.display_name.as_deref().unwrap_or(id),
                    writer: true,
                };
                let item = profile.library.0.get(skill_id).ok_or_else(missing)?;
                return item.receipt(&owner, skill_id, "unchanged");
            }
            let bytes = STANDARD.decode(&stage.data).map_err(|_| unavailable())?;
            if bytes.len() != stage.size_bytes || digest(&bytes) != stage.sha256 {
                return Err(RpcDispatchOutcome::bad_request(
                    "upload incomplete or SHA-256 mismatch",
                ));
            }
            let request = decode_archive(&bytes, &stage.slug)?;
            if stage.expires_at <= now_ms() {
                return Err(missing());
            }
            let reply = request.run(profile, id, true)?;
            let stage = profile
                .uploads
                .0
                .get_mut(&upload_id)
                .ok_or_else(unavailable)?;
            stage.skill_id = Some(field(&reply["entry"], "skillId", valid_id)?.into());
            stage.data.clear();
            Ok(reply)
        }
    }
}

// Ordinary single-disk ZIP32, regular UTF-8 text, stored or raw deflate.
// No encryption, prefixed archives, links, executables, extraction, path
// normalization, descriptors or metadata that can redirect a file.
fn decode_archive(bytes: &[u8], slug: &str) -> Checked<Request> {
    if bytes.len() > MAX_ARCHIVE || bytes.len() < 22 || !bytes.starts_with(b"PK\x03\x04") {
        return Err(invalid());
    }
    let end = bytes.len() - 22;
    let tail = &bytes[end..];
    if !tail.starts_with(b"PK\x05\x06\0\0\0\0")
        || tail[8..10] != tail[10..12]
        || tail[20..] != [0, 0]
    {
        return Err(invalid());
    }
    let u32_at = |start: usize| {
        u32::from_le_bytes([
            tail[start],
            tail[start + 1],
            tail[start + 2],
            tail[start + 3],
        ]) as u64
    };
    let count = u16::from_le_bytes([tail[10], tail[11]]) as usize;
    if !(1..=MAX_REFERENCES + 2).contains(&count)
        || u32_at(12) + u32_at(16) != end as u64
        || u32_at(12) < 46
    {
        return Err(invalid());
    }
    let zip = ZipArchive::from_slice(bytes).map_err(|_| invalid())?;
    if zip.eocd_offset() != end as u64
        || zip.directory_offset() != u32_at(16)
        || zip.entries_hint() != count as u64
    {
        return Err(invalid());
    }
    let mut content = None;
    let mut files = vec![];
    let mut seen = HashSet::new();
    let mut next = 0;
    for item in zip.entries() {
        let item = item.map_err(|_| invalid())?;
        if seen.len() >= count
            || item.local_header_offset() != next
            || item.compressed_size_hint() > MAX_ARCHIVE as u64
        {
            return Err(invalid());
        }
        let raw = item.file_path().as_bytes();
        let path = std::str::from_utf8(raw).map_err(|_| invalid())?;
        if !seen.insert(path.to_string()) {
            return Err(invalid());
        }
        let dir = path == "references/";
        let max = if path == MAIN {
            65536
        } else if valid_path(path) {
            8192
        } else if dir {
            0
        } else {
            return Err(invalid());
        };
        let mode = item.mode().value();
        if item.uncompressed_size_hint() > max as u64
            || item.mode().is_symlink()
            || (dir && (!item.is_dir() || mode & 0o170000 != 0o040000))
            || (!dir
                && (item.is_dir()
                    || !matches!(mode & 0o170000, 0 | 0o100000)
                    || mode & 0o7111 != 0))
        {
            return Err(invalid());
        }
        let cd = usize::try_from(item.central_directory_offset()).map_err(|_| invalid())?;
        let off = usize::try_from(next).map_err(|_| invalid())?;
        let central = bytes.get(cd..cd + 46).ok_or_else(invalid)?;
        let local = bytes.get(off..off + 30).ok_or_else(invalid)?;
        let flags = u16::from_le_bytes([local[6], local[7]]);
        // Only UTF-8 and compression-level flags. Ignore no name-bearing extras.
        if flags & !0x0806 != 0
            || local[4..28] != central[6..30]
            || local[28..30] != [0, 0]
            || central[30..36] != [0; 6]
        {
            return Err(invalid());
        }
        let entry = zip.get_entry(item.wayfinder()).map_err(|_| invalid())?;
        next = entry.compressed_data_range().1;
        if entry.file_path().as_bytes() != raw || next > zip.directory_offset() {
            return Err(invalid());
        }
        let data = entry.data();
        let size = item.uncompressed_size_hint() as usize;
        let body = match item.compression_method() {
            CompressionMethod::Store if size == data.len() => data.to_vec(),
            CompressionMethod::Deflate => {
                use miniz_oxide::inflate::{
                    core::{
                        decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
                        DecompressorOxide,
                    },
                    TINFLStatus,
                };
                let mut out = vec![0u8; size + 1];
                let mut state = Box::<DecompressorOxide>::default();
                let (status, used, written) = decompress(
                    &mut state,
                    data,
                    &mut out,
                    0,
                    TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
                );
                if status != TINFLStatus::Done || used != data.len() || written != size {
                    return Err(invalid());
                }
                out.truncate(size);
                out
            }
            _ => return Err(invalid()),
        };
        if rawzip::crc32(&body) != item.crc32() {
            return Err(invalid());
        }
        let text = String::from_utf8(body).map_err(|_| invalid())?;
        if path == MAIN {
            content = Some(text);
        } else if !dir {
            files.push(json!({"path":path,"content":text}));
        }
    }
    if seen.len() != count || next != zip.directory_offset() {
        return Err(invalid());
    }
    // The exact same frontmatter, file, slug, name collision and revision
    // checks as skills.library.save. This is create-only, never overwrite.
    Request::parse(
        "skills.library.save",
        &json!({
            "slug":slug,"expectedRevision":null,"content":content.ok_or_else(invalid)?,"files":files
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const ARCHIVE: &str = include_str!("../../../../tests/parity/field-notes.zip.base64");
    #[test]
    fn only_regular_authored_text_with_matching_integrity_is_decoded() {
        let data = STANDARD.decode(ARCHIVE.trim()).unwrap();
        assert!(decode_archive(&data, "field-notes").is_ok());
        assert!(decode_archive(&data, "different-name").is_err());
        let mut changed = data.clone();
        changed[40] ^= 1;
        assert!(decode_archive(&changed, "field-notes").is_err());
        let mut link = data.clone();
        let cd = link.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
        for mode in [0o120644u16, 0o100755, 0o040644, 0o10644] {
            link[cd + 40..cd + 42].copy_from_slice(&mode.to_le_bytes());
            assert!(decode_archive(&link, "field-notes").is_err());
        }
        for n in 0..data.len() {
            assert!(decode_archive(&data[..n], "field-notes").is_err());
        }
        let mut other = data.clone();
        other[30..38].copy_from_slice(b"other.md");
        assert!(decode_archive(&other, "field-notes").is_err());
        let mut extra = data.clone();
        extra.extend_from_slice(b"trailing bytes");
        assert!(decode_archive(&extra, "field-notes").is_err());
    }

    #[test]
    fn expired_stage_cannot_be_used_and_frees_reservations() {
        let owner = "1".repeat(64);
        let mut disk = Disk {
            version: VERSION.into(),
            nonce: "2".repeat(64),
            profiles: BTreeMap::from([(owner.clone(), Profile::new())]),
        };
        let actor = Principal {
            writer: true,
            admin: false,
            verified_key_id: "3".repeat(64),
        };
        let begin = || Input::Begin {
            slug: "field-notes".into(),
            size_bytes: MAX_ARCHIVE,
            sha256: "0".repeat(64),
        };
        let first = upload(&mut disk, &owner, &actor, begin()).unwrap();
        let old = first["uploadId"].as_str().unwrap().to_owned();
        assert!(upload(&mut disk, &owner, &actor, begin()).is_err());
        disk.profiles
            .get_mut(&owner)
            .unwrap()
            .uploads
            .0
            .get_mut(&old)
            .unwrap()
            .expires_at = 1;
        assert!(upload(
            &mut disk,
            &owner,
            &actor,
            Input::Chunk {
                upload_id: old.clone(),
                offset: 0,
                data: "YQ==".into()
            }
        )
        .is_err());
        assert!(upload(&mut disk, &owner, &actor, begin()).is_ok());
        assert!(!disk.profiles[&owner].uploads.0.contains_key(&old));
    }
}
