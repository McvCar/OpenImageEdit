//! 确定性 uuid / fileId。同一份 PSD 反复导出到同一目录时资源 id 不变，
//! Creator 不会把它当新资源重导，prefab 引用也不会失效。

use uuid::Uuid;

/// 固定命名空间（本项目专用）。换掉它会让所有已导出的资源 id 变化。
const NAMESPACE: Uuid = Uuid::from_u128(0x6d1e3b9a_7c42_4f8e_9a15_2b8d0c4e6f71);

fn v5(key: &str) -> Uuid {
    Uuid::new_v5(&NAMESPACE, key.as_bytes())
}

pub fn texture_uuid(res_key: &str, rel_path: &str) -> String {
    v5(&format!("{res_key}|{rel_path}#texture")).to_string()
}

pub fn sprite_uuid(res_key: &str, rel_path: &str) -> String {
    v5(&format!("{res_key}|{rel_path}#sprite-frame")).to_string()
}

pub fn folder_uuid(res_key: &str, rel_path: &str) -> String {
    v5(&format!("{res_key}|{rel_path}#folder")).to_string()
}

pub fn prefab_uuid(res_key: &str, rel_path: &str) -> String {
    v5(&format!("{res_key}|{rel_path}#prefab")).to_string()
}

pub fn json_uuid(res_key: &str, rel_path: &str) -> String {
    v5(&format!("{res_key}|{rel_path}#json")).to_string()
}

/// Cocos `cc.PrefabInfo.fileId`：22 字符 base64url（16 字节哈希，无填充）。
pub fn file_id(res_key: &str, node_path: &str, stable_id: u32) -> String {
    let uuid = v5(&format!("{res_key}|{node_path}|{stable_id}#fileid"));
    base64url(uuid.as_bytes())
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 1);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(ALPHABET[(b0 >> 2) as usize] as char);
        out.push(ALPHABET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(b2 & 0x3f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_distinct() {
        let a = texture_uuid("D:/x.psd", "images/a.png");
        let b = texture_uuid("D:/x.psd", "images/a.png");
        let c = texture_uuid("D:/x.psd", "images/b.png");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn file_id_is_22_chars() {
        let id = file_id("D:/x.psd", "/组/图层", 7);
        assert_eq!(id.len(), 22);
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
