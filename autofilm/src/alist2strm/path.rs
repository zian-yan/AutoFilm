use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

use crate::extensions::ISO_EXT;

pub fn suffix_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, ext)) => format!(".{}", ext.to_ascii_lowercase()),
        None => String::new(),
    }
}

pub fn is_bdmv_file(full_path: &str, name: &str) -> bool {
    full_path.contains("/BDMV/STREAM/") && suffix_of(name) == ".m2ts"
}

pub fn bdmv_root(full_path: &str) -> Option<String> {
    full_path
        .find("/BDMV/")
        .map(|index| full_path[..index].to_string())
        .filter(|root| !root.is_empty())
}

pub fn movie_title_from_bdmv_root(root: &str) -> String {
    root.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or("BDMV")
        .to_string()
}

pub fn join_alist_path(parent: &str, name: &str) -> String {
    let parent = parent.trim_end_matches('/');
    if parent.is_empty() {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

pub fn download_url(server_url: &str, base_path: &str, full_path: &str, sign: &str) -> String {
    let abs_path = format!(
        "{}{}",
        base_path.trim_end_matches('/'),
        ensure_leading_slash(full_path)
    );
    let mut url = format!(
        "{}/d{}",
        server_url.trim_end_matches('/'),
        encode_path(&abs_path)
    );
    if !sign.is_empty() {
        url.push_str("?sign=");
        url.push_str(sign);
    }
    url
}

// 路径推导需要同时拿到远端路径、扫描根、输出根与两部分扩展名集合；
// 拆成结构体只是把同一批参数换个位置，调用点反而更绕。
#[allow(clippy::too_many_arguments)]
pub fn local_path(
    full_path: &str,
    name: &str,
    source_dir: &str,
    target_dir: &Path,
    flatten_mode: bool,
    bdmv_root: Option<&str>,
    strm_exts: &HashSet<String>,
    iso_bases: &HashSet<String>,
) -> PathBuf {
    if let Some(bdmv_root) = bdmv_root {
        let movie_title = movie_title_from_bdmv_root(bdmv_root);
        let file_name = format!("{}.strm", safe_file_name(&movie_title, "BDMV"));
        return if flatten_mode {
            target_dir.join(file_name)
        } else {
            target_dir
                .join(sanitize_components(&relative_from_source(
                    bdmv_root, source_dir,
                )))
                .join(file_name)
        };
    }

    let suffix = suffix_of(name);
    let renamed = renamed_companion_name(name, &suffix, strm_exts, iso_bases);

    let local_path = if flatten_mode {
        target_dir.join(safe_file_name(
            renamed.as_deref().unwrap_or(name),
            "unnamed",
        ))
    } else {
        let mut relative = sanitize_components(&relative_from_source(full_path, source_dir));
        if relative.file_name().is_none() {
            relative.push(safe_file_name(name, "unnamed"));
        }
        if let Some(renamed) = &renamed {
            relative.set_file_name(safe_file_name(renamed, "unnamed"));
        }
        target_dir.join(relative)
    };

    strm_file_path(local_path, &suffix, strm_exts)
}

fn renamed_companion_name(
    name: &str,
    suffix: &str,
    strm_exts: &HashSet<String>,
    iso_bases: &HashSet<String>,
) -> Option<String> {
    if !strm_exts.contains(ISO_EXT) || strm_exts.contains(suffix) || iso_bases.is_empty() {
        return None;
    }

    let base = iso_base_of(name, iso_bases)?;
    let rest = &name[base.len()..];
    let already_iso = rest
        .get(..ISO_EXT.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(ISO_EXT))
        && rest.as_bytes().get(ISO_EXT.len()) == Some(&b'.');
    if already_iso {
        return None;
    }

    Some(format!("{base}{ISO_EXT}{rest}"))
}

fn iso_base_of<'a>(name: &str, iso_bases: &'a HashSet<String>) -> Option<&'a str> {
    iso_bases
        .iter()
        .filter(|base| {
            name.len() > base.len()
                && name.as_bytes()[base.len()] == b'.'
                && name
                    .get(..base.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(base))
        })
        .max_by_key(|base| base.len())
        .map(String::as_str)
}

fn strm_file_path(local_path: PathBuf, suffix: &str, strm_exts: &HashSet<String>) -> PathBuf {
    if !strm_exts.contains(suffix) {
        return local_path;
    }

    let mut local_path = local_path;
    if suffix == ISO_EXT {
        local_path.set_extension(format!("{}.strm", ISO_EXT.trim_start_matches('.')));
    } else {
        local_path.set_extension("strm");
    }
    local_path
}

pub fn local_dir(
    source_dir: &str,
    target_dir: &Path,
    remote_dir: &str,
    flatten_mode: bool,
) -> Option<PathBuf> {
    if flatten_mode {
        return None;
    }
    Some(target_dir.join(sanitize_components(&relative_from_source(
        remote_dir, source_dir,
    ))))
}

fn sanitize_components(path: &Path) -> PathBuf {
    let mut sanitized = PathBuf::new();
    for component in path.components() {
        let Component::Normal(part) = component else {
            continue;
        };

        #[cfg(not(windows))]
        sanitized.push(part);

        #[cfg(windows)]
        {
            let segment = sanitize_segment(&part.to_string_lossy());
            if !segment.is_empty() {
                sanitized.push(segment);
            }
        }
    }
    sanitized
}

#[cfg(windows)]
const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[cfg(windows)]
fn sanitize_segment(segment: &str) -> String {
    let replaced: String = segment
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            ch if (ch as u32) < 0x20 => '_',
            ch => ch,
        })
        .collect();

    let trimmed = replaced.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return String::new();
    }

    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        return format!("_{trimmed}");
    }
    trimmed.to_string()
}

fn safe_file_name(name: &str, fallback: &str) -> String {
    let path = Path::new(name);
    let candidate = path.file_name().map(Path::new).unwrap_or(Path::new(""));
    let sanitized = sanitize_components(candidate);
    match sanitized.to_str() {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => fallback.to_string(),
    }
}

fn relative_from_source(path: &str, source_dir: &str) -> PathBuf {
    let source = source_dir.trim_end_matches('/');
    let relative = path
        .strip_prefix(source)
        .unwrap_or(path)
        .trim_start_matches('/');
    PathBuf::from(relative)
}

fn ensure_leading_slash(path: &str) -> String {
    if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(urlencoding::encode)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video_exts() -> HashSet<String> {
        crate::extensions::VIDEO_EXTS
            .iter()
            .map(|ext| (*ext).to_string())
            .collect()
    }

    fn exts(values: &[&str]) -> HashSet<String> {
        values.iter().map(|ext| (*ext).to_string()).collect()
    }

    fn iso_bases(values: &[&str]) -> HashSet<String> {
        exts(values)
    }

    fn lp(
        full_path: &str,
        name: &str,
        source_dir: &str,
        target_dir: &Path,
        flatten_mode: bool,
        bdmv_root: Option<&str>,
        strm_exts: &HashSet<String>,
    ) -> PathBuf {
        local_path(
            full_path,
            name,
            source_dir,
            target_dir,
            flatten_mode,
            bdmv_root,
            strm_exts,
            &HashSet::new(),
        )
    }

    #[test]
    fn joins_alist_paths_without_double_slashes() {
        assert_eq!(join_alist_path("/", "movie.mkv"), "/movie.mkv");
        assert_eq!(join_alist_path("/media", "movie.mkv"), "/media/movie.mkv");
    }

    #[test]
    fn extracts_bdmv_root_and_title() {
        let full_path = "/电影/Example/BDMV/STREAM/00001.m2ts";
        assert!(is_bdmv_file(full_path, "00001.m2ts"));
        assert_eq!(bdmv_root(full_path).as_deref(), Some("/电影/Example"));
        assert_eq!(movie_title_from_bdmv_root("/电影/Example"), "Example");
    }

    #[test]
    fn download_url_does_not_encode_sign() {
        let url = download_url(
            "http://192.168.10.15:5255",
            "",
            "/media/movie.mkv",
            "SGzogi30rKyG5MVNVuwREmRYhE4iDlKcIGIGqpR1m9c=:0",
        );
        assert_eq!(
            url,
            "http://192.168.10.15:5255/d/media/movie.mkv?sign=SGzogi30rKyG5MVNVuwREmRYhE4iDlKcIGIGqpR1m9c=:0"
        );
    }

    #[test]
    fn download_url_without_sign_has_no_query() {
        let url = download_url("http://192.168.10.15:5255", "", "/media/movie.mkv", "");
        assert_eq!(url, "http://192.168.10.15:5255/d/media/movie.mkv");
    }

    #[test]
    fn local_path_converts_video_ext_to_strm() {
        let target_dir = Path::new("/media/ani");
        assert_eq!(
            lp(
                "/ani/2026/01.mkv",
                "01.mkv",
                "/ani",
                target_dir,
                false,
                None,
                &video_exts()
            ),
            PathBuf::from("/media/ani/2026/01.strm")
        );
        assert_eq!(
            lp(
                "/ani/2026/01.mkv",
                "01.mkv",
                "/ani",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from("/media/ani/01.strm")
        );
    }

    #[test]
    fn local_path_keeps_iso_suffix_before_strm() {
        let target_dir = Path::new("/media/movies");
        let strm_exts = exts(&[".iso", ".mkv"]);

        assert_eq!(
            lp(
                "/movies/2026/沙丘.iso",
                "沙丘.iso",
                "/movies",
                target_dir,
                false,
                None,
                &strm_exts
            ),
            PathBuf::from("/media/movies/2026/沙丘.iso.strm")
        );
        assert_eq!(
            lp(
                "/movies/沙丘.iso",
                "沙丘.iso",
                "/movies",
                target_dir,
                true,
                None,
                &strm_exts
            ),
            PathBuf::from("/media/movies/沙丘.iso.strm")
        );

        assert_eq!(
            lp(
                "/movies/DUNE.ISO",
                "DUNE.ISO",
                "/movies",
                target_dir,
                true,
                None,
                &strm_exts
            ),
            PathBuf::from("/media/movies/DUNE.iso.strm")
        );

        assert_eq!(
            lp(
                "/movies/DUNE.mkv",
                "DUNE.mkv",
                "/movies",
                target_dir,
                true,
                None,
                &strm_exts
            ),
            PathBuf::from("/media/movies/DUNE.strm")
        );
    }

    #[test]
    fn local_path_ignores_exts_outside_strm_list() {
        let target_dir = Path::new("/media/movies");

        assert_eq!(
            lp(
                "/movies/沙丘.iso",
                "沙丘.iso",
                "/movies",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from("/media/movies/沙丘.iso")
        );

        assert_eq!(
            lp(
                "/movies/DUNE.mkv",
                "DUNE.mkv",
                "/movies",
                target_dir,
                true,
                None,
                &exts(&[".iso"])
            ),
            PathBuf::from("/media/movies/DUNE.mkv")
        );
    }

    #[test]
    fn companion_files_follow_iso_rename() {
        let target_dir = Path::new("/media/movies");
        let strm_exts = exts(&[".iso", ".mkv"]);
        let bases = iso_bases(&["Hotel.Transylvania.2012.1080p.BluRay.AVC.DTS-HD.MA.5.1-FGT"]);
        let movie = "Hotel.Transylvania.2012.1080p.BluRay.AVC.DTS-HD.MA.5.1-FGT";

        assert_eq!(
            local_path(
                &format!("/movies/2026/{movie}.zh-cn.srt"),
                &format!("{movie}.zh-cn.srt"),
                "/movies",
                target_dir,
                false,
                None,
                &strm_exts,
                &bases
            ),
            PathBuf::from(format!("/media/movies/2026/{movie}.iso.zh-cn.srt"))
        );

        assert_eq!(
            local_path(
                &format!("/movies/{movie}.zh-cn.srt"),
                &format!("{movie}.zh-cn.srt"),
                "/movies",
                target_dir,
                true,
                None,
                &strm_exts,
                &bases
            ),
            PathBuf::from(format!("/media/movies/{movie}.iso.zh-cn.srt"))
        );

        for (name, expected) in [
            (format!("{movie}.srt"), format!("{movie}.iso.srt")),
            (format!("{movie}.jpg"), format!("{movie}.iso.jpg")),
        ] {
            assert_eq!(
                local_path(
                    &format!("/movies/{name}"),
                    &name,
                    "/movies",
                    target_dir,
                    true,
                    None,
                    &strm_exts,
                    &bases
                ),
                target_dir.join(expected)
            );
        }

        let already = format!("{movie}.iso.zh-cn.srt");
        assert_eq!(
            local_path(
                &format!("/movies/{already}"),
                &already,
                "/movies",
                target_dir,
                true,
                None,
                &strm_exts,
                &bases
            ),
            target_dir.join(&already)
        );
    }

    #[test]
    fn companion_rename_respects_boundaries_and_config() {
        let target_dir = Path::new("/media/movies");
        let with_iso = exts(&[".iso", ".mkv"]);

        assert_eq!(
            local_path(
                "/movies/Movie.zh-cn.srt",
                "Movie.zh-cn.srt",
                "/movies",
                target_dir,
                true,
                None,
                &with_iso,
                &HashSet::new()
            ),
            target_dir.join("Movie.zh-cn.srt")
        );

        assert_eq!(
            local_path(
                "/movies/Movie2.zh-cn.srt",
                "Movie2.zh-cn.srt",
                "/movies",
                target_dir,
                true,
                None,
                &with_iso,
                &iso_bases(&["Movie"])
            ),
            target_dir.join("Movie2.zh-cn.srt")
        );

        assert_eq!(
            local_path(
                "/movies/A.B.zh-cn.ass",
                "A.B.zh-cn.ass",
                "/movies",
                target_dir,
                true,
                None,
                &with_iso,
                &iso_bases(&["A", "A.B"])
            ),
            target_dir.join("A.B.iso.zh-cn.ass")
        );

        assert_eq!(
            local_path(
                "/movies/HOTEL.zh-cn.srt",
                "HOTEL.zh-cn.srt",
                "/movies",
                target_dir,
                true,
                None,
                &with_iso,
                &iso_bases(&["Hotel"])
            ),
            target_dir.join("Hotel.iso.zh-cn.srt")
        );

        assert_eq!(
            local_path(
                "/movies/Movie.zh-cn.srt",
                "Movie.zh-cn.srt",
                "/movies",
                target_dir,
                true,
                None,
                &exts(&[".mkv"]),
                &iso_bases(&["Movie"])
            ),
            target_dir.join("Movie.zh-cn.srt")
        );
    }

    #[test]
    fn local_path_rejects_parent_directory_escapes() {
        let target_dir = Path::new("/media/ani");

        assert_eq!(
            lp(
                "/ani/../../etc/cron.d/evil.mkv",
                "evil.mkv",
                "/ani",
                target_dir,
                false,
                None,
                &video_exts()
            ),
            PathBuf::from("/media/ani/etc/cron.d/evil.strm")
        );

        assert_eq!(
            lp(
                "/ani/x.mkv",
                "/etc/passwd",
                "/ani",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from("/media/ani/passwd")
        );

        let escaped = lp(
            "/ani/..",
            "..",
            "/ani",
            target_dir,
            true,
            None,
            &video_exts(),
        );
        assert_eq!(escaped, PathBuf::from("/media/ani/unnamed"));
    }

    #[test]
    fn local_path_stays_inside_target_dir_for_bdmv() {
        let target_dir = Path::new("/media/ani");
        let path = lp(
            "/ani/../../etc/BDMV/STREAM/00001.m2ts",
            "00001.m2ts",
            "/ani",
            target_dir,
            false,
            Some("/ani/../../etc"),
            &video_exts(),
        );

        assert!(
            path.starts_with(target_dir),
            "path escaped: {}",
            path.display()
        );
    }

    #[test]
    fn local_dir_maps_remote_dir_to_target_subtree() {
        let target_dir = Path::new("/media/ani");
        assert_eq!(
            local_dir("/ani", target_dir, "/ani/2026/01", false),
            Some(PathBuf::from("/media/ani/2026/01"))
        );
        assert_eq!(local_dir("/ani", target_dir, "/ani/2026", true), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_illegal_characters_and_reserved_names_are_fixed() {
        let target_dir = Path::new(r"C:\media");

        assert_eq!(
            lp(
                "/ani/CON",
                "CON",
                "/ani",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from(r"C:\media\_CON")
        );

        assert_eq!(
            lp(
                "/ani/a?b*.mkv",
                "a?b*.mkv",
                "/ani",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from(r"C:\media\a_b_.strm")
        );

        assert_eq!(
            lp(
                "/ani/trailing.",
                "trailing.",
                "/ani",
                target_dir,
                true,
                None,
                &video_exts()
            ),
            PathBuf::from(r"C:\media\trailing")
        );
    }
}
