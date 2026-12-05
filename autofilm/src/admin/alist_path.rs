//! AList 远端路径的归一化与包含关系判断。
//!
//! 浏览页、子树运行匹配与前端展示必须共用同一套规则：此前有三份实现（浏览用
//! 「按段过滤空串」、目录选择用「去尾斜杠」、配置校验用另一套），同一个目录在
//! 不同入口会被算成不同字符串，表现为「明明在源路径下却提示没有关联任务」。

/// 归一成 `/a/b` 形式：补前导斜杠、丢掉空段（含重复斜杠）、去掉尾部斜杠。
///
/// 不做 `..` 消解——AList 上的路径就是字面量，擅自化简反而可能越过任务源目录。
pub fn normalize(raw: &str) -> String {
    let trimmed = raw.trim();
    let segments: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    if segments.is_empty() {
        return "/".to_string();
    }
    format!("/{}", segments.join("/"))
}

/// `path` 是否等于 `root` 或位于其下（按路径段判断，`/a/b2` 不属于 `/a/b`）。
pub fn is_under(path: &str, root: &str) -> bool {
    let path = normalize(path);
    let root = normalize(root);
    if root == "/" {
        return true;
    }
    path == root || path.starts_with(&format!("{root}/"))
}

/// 拼一层子目录，避免 `//` 与丢斜杠。
pub fn join(parent: &str, name: &str) -> String {
    let parent = normalize(parent);
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// 上一级；已在根目录时返回 `None`。
pub fn parent(path: &str) -> Option<String> {
    let path = normalize(path);
    if path == "/" {
        return None;
    }
    match path.rfind('/') {
        Some(0) | None => Some("/".to_string()),
        Some(index) => Some(path[..index].to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_to_absolute_lexical_form() {
        assert_eq!(normalize(""), "/");
        assert_eq!(normalize("   "), "/");
        assert_eq!(normalize("媒体库"), "/媒体库");
        assert_eq!(normalize("  /媒体库/国产剧/  "), "/媒体库/国产剧");
        assert_eq!(normalize("/媒体库//动漫///"), "/媒体库/动漫");
        // `..` 原样保留：AList 上的路径是字面量，化简会改变匹配语义。
        assert_eq!(normalize("/a/../b"), "/a/../b");
    }

    #[test]
    fn joins_and_computes_parents() {
        assert_eq!(join("/", "动漫"), "/动漫");
        assert_eq!(join("/媒体库", "动漫"), "/媒体库/动漫");
        assert_eq!(join("/媒体库/", "动漫"), "/媒体库/动漫");

        assert_eq!(parent("/"), None);
        assert_eq!(parent("/动漫"), Some("/".to_string()));
        assert_eq!(parent("/媒体库/动漫"), Some("/媒体库".to_string()));
    }

    #[test]
    fn containment_is_segment_wise() {
        assert!(is_under("/媒体库/动漫/86 -不存在的战区", "/媒体库/动漫"));
        assert!(is_under("/媒体库/动漫", "/媒体库/动漫/"));
        assert!(!is_under("/媒体库/动漫2", "/媒体库/动漫"));
        assert!(!is_under("/媒体库", "/媒体库/动漫"));
        assert!(is_under("/任意", "/"));
        assert!(is_under("/", "/"));
    }
}
