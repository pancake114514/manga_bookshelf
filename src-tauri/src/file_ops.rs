//! 文件操作工具 — 与 Python 版 utils/file_utils.py 对等

use std::fs;
use std::path::Path;

use crate::config::is_supported_image;

/// 自然排序的分段：数字段按数值比较，其余按字符比较。
/// 声明顺序即优先级——数字段排在字母段之前（1.png 在 a.png 前）。
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NatSeg {
    Num(u128),
    Ch(char),
}

/// 页序比较键：数字段按数值成序，未补零命名（1/2/…/10）不再退化成 1,10,2；
/// 已补零的库字典序本就等价，键相同。数值相同的补零/不补零（0001 与 1）用整串
/// 兜底，保证顺序确定而非依赖稳定排序的输入顺序。
pub(crate) fn natural_key(name: &str) -> (Vec<NatSeg>, String) {
    let lowered = name.to_lowercase();
    let chars: Vec<char> = lowered.chars().collect();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let digits: String = chars[start..i].iter().collect();
            keys.push(NatSeg::Num(digits.parse::<u128>().unwrap_or(u128::MAX)));
        } else {
            keys.push(NatSeg::Ch(chars[i]));
            i += 1;
        }
    }
    (keys, lowered)
}

/// 收集目录中所有支持格式的图片文件，按自然顺序升序排列。
/// 以 '.' 开头的隐藏文件及子目录不收集。
pub fn collect_images(directory: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    // 读目录失败必须上抛：吞成空列表会让上层"成功导入 0 张"并建出空对象
    let entries = fs::read_dir(directory)
        .map_err(|e| format!("读取目录失败（{directory}）：{e}"))?;
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
        .filter(|n| !n.starts_with('.'))
        .filter(|n| is_supported_image(n))
        .collect();
    names.sort_by_key(|n| natural_key(n));
    for name in names {
        result.push(
            Path::new(directory)
                .join(&name)
                .to_string_lossy()
                .to_string(),
        );
    }
    Ok(result)
}

/// 将图片复制到存储目录，保留原文件名；目标已存在时在扩展名前加 (1)、(2)… 递增。
/// 使用 OpenOptions::create_new 原子占位消除 TOCTOU 竞态，复制失败清理残余文件。
/// 返回 (filename, dest_path)，失败返回 None。
pub fn copy_image_keep_name(src_path: &str, storage_obj_dir: &str) -> Option<(String, String)> {
    let _ = fs::create_dir_all(storage_obj_dir);
    let src = Path::new(src_path);
    let orig = src.file_name()?.to_str()?.to_string();
    let (stem, ext) = match src.extension().and_then(|e| e.to_str()) {
        Some(e) => (orig.trim_end_matches(e).trim_end_matches('.'), format!(".{e}")),
        None => (orig.as_str(), String::new()),
    };

    let mut n: i64 = 0;
    let (filename, dest_path, mut dst_file) = loop {
        let fname = if n == 0 {
            orig.clone()
        } else {
            format!("{stem}({n}){ext}")
        };
        let dest = Path::new(storage_obj_dir).join(&fname);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
        {
            Ok(f) => break (fname, dest, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
            }
            Err(e) => {
                log::warn!("创建目标图片文件失败: {e} | {}", dest.display());
                return None;
            }
        }
    };

    let mut src_file = match fs::File::open(src_path) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("打开源图片失败: {e} | {src_path}");
            let _ = fs::remove_file(&dest_path);
            return None;
        }
    };
    match std::io::copy(&mut src_file, &mut dst_file) {
        Ok(_) => Some((filename, dest_path.to_string_lossy().to_string())),
        Err(e) => {
            log::warn!("图片复制失败: {e} | {src_path}");
            let _ = fs::remove_file(&dest_path);
            None
        }
    }
}

/// 扫描目录，返回封面缩略图文件（.thumb 文件，如 ".thumb.jpg" / ".thumb.webp"）。
/// 约定：文件名以 ".thumb" 开头即为封面候选，不进入正文（collect_images 的
/// 隐藏文件过滤天然跳过它们）。无扩展名的 ".thumb" 按魔数识别，按自然顺序确定选择首个合法候选项。
pub fn find_thumb_cover(directory: &str) -> Option<String> {
    let entries = fs::read_dir(directory).ok()?;
    let mut candidates: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.filter_map(|e| e.ok()) {
        let name = match entry.file_name().to_str() {
            Some(n) => n.to_string(),
            None => continue,
        };
        if !name.to_lowercase().starts_with(".thumb") {
            continue;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        candidates.push((name, path));
    }
    candidates.sort_by_key(|a| natural_key(&a.0));

    for (name, path) in candidates {
        let lower = name.to_lowercase();
        if is_supported_image(&lower) {
            // .thumb.jpg / .thumb.webp 等常规扩展名形态
            return Some(path.to_string_lossy().to_string());
        }
        // 无扩展名（.thumb）或非扩展名形态（.thumbXXX）：只读前 12 字节嗅探魔数
        if !lower[6..].starts_with('.') {
            if let Ok(Some(_)) = sniff_image_file(&path) {
                return Some(path.to_string_lossy().to_string());
            }
        }
    }
    None
}

/// 读取文件前 12 字节按魔数识别图片格式，避免整文件读入内存。
pub(crate) fn sniff_image_file(path: &Path) -> Result<Option<&'static str>, String> {
    use std::io::Read;
    let mut file = fs::File::open(path)
        .map_err(|e| format!("读取文件失败（{}）：{e}", path.display()))?;
    let mut buf = [0u8; 12];
    let n = file
        .read(&mut buf)
        .map_err(|e| format!("读取文件头失败（{}）：{e}", path.display()))?;
    Ok(sniff_image_format(&buf[..n]))
}

/// 按魔数识别图片格式（jpeg/png/gif/bmp/webp/tiff），非图片返回 None。
pub(crate) fn sniff_image_format(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\xff\xd8\xff") {
        return Some("jpeg");
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if data.starts_with(b"BM") {
        return Some("bmp");
    }
    // RIFF....WEBP（需要完整 12 字节头）
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some("webp");
    }
    // TIFF：小端 II*\0 或大端 MM\0*
    if data.starts_with(b"II\x2a\x00") || data.starts_with(b"MM\x00\x2a") {
        return Some("tiff");
    }
    None
}

/// 校验是否是合法 Windows 路径名
pub fn validate_windows_path_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("名称不能为空".to_string());
    }
    // 按字符数而非字节数：中文名 200 个字符约 600 字节，按字节判会误拒
    if name.chars().count() > 200 {
        return Err("名称过长（最多 200 个字符）".to_string());
    }
    // 控制字符不可能出现在合法路径名里，放行会让目录名无法在资源管理器中打开
    if let Some(c) = name.chars().find(|c| c.is_control()) {
        return Err(format!("包含控制字符：U+{:04X}", c as u32));
    }
    let illegal_chars = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    let bad: Vec<char> = name.chars().filter(|c| illegal_chars.contains(c)).collect();
    if !bad.is_empty() {
        let unique: String = {
            let mut seen: std::collections::HashSet<char> = std::collections::HashSet::new();
            let mut result = String::new();
            for c in &bad {
                if seen.insert(*c) {
                    result.push(*c);
                }
            }
            result
        };
        return Err(format!("包含非法字符：{unique}"));
    }
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5",
        "COM6", "COM7", "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4",
        "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    // Windows 会忽略保留名后的空格/点（"CON .txt" 等价于 CON），故先 trim
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_uppercase();
    if reserved.contains(&stem.as_str()) {
        return Err(format!("'{name}' 是 Windows 保留名称"));
    }
    if name != name.trim_matches(|c| c == '.' || c == ' ') {
        return Err("名称不能以点或空格开头/结尾".to_string());
    }
    Ok(())
}

// ── 单元测试（对标原 Python 版 test_file_utils 语义）────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ms_test_fo_{tag}_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn mk_img(dir: &std::path::Path, name: &str) -> String {
        let img = image::RgbImage::from_pixel(40, 60, image::Rgb([200, 100, 50]));
        let p = dir.join(name);
        img.save(&p).unwrap();
        p.to_string_lossy().to_string()
    }

    #[test]
    fn collect_images_filters_supported_and_hidden() {
        let d = tmp("collect");
        mk_img(&d, "a.png");
        mk_img(&d, "b.jpg");
        fs::write(d.join("c.txt"), "x").unwrap();
        fs::write(d.join(".hidden.png"), "x").unwrap();
        let names: Vec<String> = collect_images(d.to_str().unwrap())
            .unwrap()
            .into_iter()
            .map(|p| PathBuf::from(p).file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 2, "只收集受支持格式且跳过隐藏文件: {names:?}");
        assert!(names.contains(&"a.png".to_string()));
        assert!(names.contains(&"b.jpg".to_string()));
    }

    #[test]
    fn collect_images_sorts_numbers_naturally() {
        let d = tmp("nat");
        for n in ["10.png", "2.png", "1.png", "p10.jpg", "a.png", "p02.jpg"] {
            mk_img(&d, n);
        }
        let names: Vec<String> = collect_images(d.to_str().unwrap())
            .unwrap()
            .into_iter()
            .map(|p| PathBuf::from(p).file_name().unwrap().to_string_lossy().to_string())
            .collect();
        // 数字段按数值成序（字典序会得到 1,10,2）；数字段先于字母段
        assert_eq!(
            names,
            vec!["1.png", "2.png", "10.png", "a.png", "p02.jpg", "p10.jpg"],
            "{names:?}"
        );
    }

    #[test]
    fn collect_images_padded_names_keep_lexical_order() {
        let d = tmp("natpad");
        for n in ["0003.jpg", "0001.jpg", "0010.jpg"] {
            mk_img(&d, n);
        }
        let names: Vec<String> = collect_images(d.to_str().unwrap())
            .unwrap()
            .into_iter()
            .map(|p| PathBuf::from(p).file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["0001.jpg", "0003.jpg", "0010.jpg"], "补零库应等同字典序");
    }

    #[test]
    fn collect_images_tiebreak_is_deterministic_for_padded_and_bare() {
        let d = tmp("nattie");
        for n in ["1.png", "0001.png"] {
            mk_img(&d, n);
        }
        let names: Vec<String> = collect_images(d.to_str().unwrap())
            .unwrap()
            .into_iter()
            .map(|p| PathBuf::from(p).file_name().unwrap().to_string_lossy().to_string())
            .collect();
        // 数值相同 → 整串兜底（'0' < '1'），不依赖 read_dir 返回顺序
        assert_eq!(names, vec!["0001.png", "1.png"], "{names:?}");
    }

    #[test]
    fn copy_keeps_original_name() {
        let src_dir = tmp("cpkeep");
        let dst_dir = tmp("cpkeep2");
        let src = mk_img(&src_dir, "我的照片.png");
        let (fname, dest) = copy_image_keep_name(&src, dst_dir.to_str().unwrap()).unwrap();
        assert_eq!(fname, "我的照片.png");
        assert!(dst_dir.join("我的照片.png").is_file());
        assert_eq!(dest, dst_dir.join("我的照片.png").to_string_lossy().to_string());
    }

    #[test]
    fn copy_appends_counter_on_collision() {
        let src_dir = tmp("cpcoll");
        let dst_dir = tmp("cpcoll2");
        let src = mk_img(&src_dir, "dup.jpg");
        // 第一次 → 原名；第二、三次 → (1)、(2)
        let (f1, _) = copy_image_keep_name(&src, dst_dir.to_str().unwrap()).unwrap();
        let (f2, _) = copy_image_keep_name(&src, dst_dir.to_str().unwrap()).unwrap();
        let (f3, _) = copy_image_keep_name(&src, dst_dir.to_str().unwrap()).unwrap();
        assert_eq!(f1, "dup.jpg");
        assert_eq!(f2, "dup(1).jpg");
        assert_eq!(f3, "dup(2).jpg");
        assert!(dst_dir.join("dup.jpg").is_file());
        assert!(dst_dir.join("dup(1).jpg").is_file());
        assert!(dst_dir.join("dup(2).jpg").is_file());
    }

    #[test]
    fn copy_collision_preserves_extensionless_and_multi_dot() {
        let src_dir = tmp("cpext");
        let dst_dir = tmp("cpext2");
        let p = src_dir.join("archive.tar.gz");
        std::fs::write(&p, "x").unwrap();
        let (f1, _) = copy_image_keep_name(p.to_str().unwrap(), dst_dir.to_str().unwrap()).unwrap();
        let (f2, _) = copy_image_keep_name(p.to_str().unwrap(), dst_dir.to_str().unwrap()).unwrap();
        assert_eq!(f1, "archive.tar.gz");
        assert_eq!(f2, "archive.tar(1).gz", "多扩展名只按最后一段处理");
    }

    #[test]
    fn validate_path_name_rules() {
        assert!(validate_windows_path_name("正常名字").is_ok());
        assert!(validate_windows_path_name("带 空格-1").is_ok());
        for bad in ["a/b", "a\\b", "..", "a:b", "a?b", "a*b", "a<b", "a|b", ""] {
            assert!(validate_windows_path_name(bad).is_err(), "应拒绝: {bad:?}");
        }
    }

    #[test]
    fn thumb_cover_detection() {
        let d = tmp("thumb");
        // 常规扩展名形态 .thumb.jpg
        mk_img(&d, ".thumb.jpg");
        assert!(find_thumb_cover(d.to_str().unwrap()).is_some(), ".thumb.jpg 应被识别");
        // 纯 .thumb（无扩展名）按魔数识别：先存为 png 再改名去掉扩展名
        let d2 = tmp("thumb2");
        let png_path = d2.join("cover.png");
        image::RgbImage::from_pixel(30, 40, image::Rgb([1, 2, 3])).save(&png_path).unwrap();
        let p = d2.join(".thumb");
        fs::rename(&png_path, &p).unwrap();
        assert!(find_thumb_cover(d2.to_str().unwrap()).is_some(), "无扩展名 .thumb（png 魔数）应被识别");
        // 伪 .thumb（非图片内容）应被忽略
        let d3 = tmp("thumb3");
        fs::write(d3.join(".thumb"), "not an image at all").unwrap();
        assert!(find_thumb_cover(d3.to_str().unwrap()).is_none(), "非图片 .thumb 应被忽略");
        // 无 .thumb 时返回 None
        let d4 = tmp("thumb4");
        mk_img(&d4, "a.png");
        assert!(find_thumb_cover(d4.to_str().unwrap()).is_none());
    }

    #[test]
    fn sniff_format_matches_magic_numbers() {
        assert_eq!(sniff_image_format(b"\xff\xd8\xff\xe0\x00\x10JFIF\x00"), Some("jpeg"));
        assert_eq!(sniff_image_format(b"\x89PNG\r\n\x1a\n\x00\x00"), Some("png"));
        assert_eq!(sniff_image_format(b"GIF89a......"), Some("gif"));
        assert_eq!(sniff_image_format(b"RIFF\x00\x00\x00\x00WEBPVP8 "), Some("webp"));
        assert_eq!(sniff_image_format(b"BM\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"), Some("bmp"));
        assert_eq!(sniff_image_format(b"II\x2a\x00\x08\x00\x00\x00"), Some("tiff"));
        assert_eq!(sniff_image_format(b"MM\x00\x2a\x00\x00\x00\x08"), Some("tiff"));
        assert_eq!(sniff_image_format(b"random text data here!!"), None);
        assert_eq!(sniff_image_format(b"\xff"), None, "过短输入");
    }

    #[test]
    fn sniff_image_file_reads_header_only_and_rejects_disguised_text() {
        let d = tmp("sniffile");
        let real = d.join("real.jpg");
        mk_img(&d, "real.jpg");
        assert_eq!(sniff_image_file(&real).unwrap(), Some("jpeg"));

        let fake = d.join("fake.jpg");
        fs::write(&fake, b"this is actually plain text pretending to be jpeg").unwrap();
        assert_eq!(sniff_image_file(&fake).unwrap(), None);
    }

    #[test]
    fn collect_images_ignores_subdirectories_with_image_extension() {
        let d = tmp("imgdir");
        mk_img(&d, "page01.png");
        fs::create_dir_all(d.join("cover.jpg")).unwrap();
        let imgs = collect_images(d.to_str().unwrap()).unwrap();
        assert_eq!(imgs.len(), 1);
        assert!(imgs[0].ends_with("page01.png"));
    }

    #[test]
    fn find_thumb_cover_is_deterministic_across_multiple_candidates() {
        let d = tmp("multithumb");
        mk_img(&d, ".thumb_z.jpg");
        mk_img(&d, ".thumb_a.jpg");
        let chosen = find_thumb_cover(d.to_str().unwrap()).unwrap();
        assert!(chosen.ends_with(".thumb_a.jpg"), "应确定性选中自然序首个封面: {chosen}");
    }
}
