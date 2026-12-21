//! Windows 旧技能内链接的实体化计划：把指向技能内部的链接换成普通文件再迁移。
//!
//! 只根据只读扫描得到的条目清单推导，绝不沿链接访问磁盘，因此越界目标既不会被读取，
//! 也不会因为扫描之后链接被改指而混入备份。

use std::collections::{BTreeMap, HashMap};

/// 链式链接的最大跳数，超过即视为循环。
const MAX_HOPS: usize = 40;
/// 每个技能实体化后的上限：目录链接可以层层相互引用，展开量可能成倍增长。
const MAX_ENTRIES: usize = 10_000;
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) enum Node {
    Dir,
    File { size: u64 },
    Link { target: String },
}

/// 旧中枢的条目清单，键为 `hub/<技能>/…` 形式的 `/` 分隔相对路径。
pub(crate) struct LinkTree {
    nodes: BTreeMap<String, Node>,
    /// Windows 路径不区分大小写：小写键 → 实际写法。
    actual: HashMap<String, String>,
    children: HashMap<String, Vec<String>>,
    /// 旧中枢绝对路径的各种写法（已规范化为小写、`/` 分隔），用来识别联接的绝对目标。
    hub_roots: Vec<String>,
}

/// 实体化时要写入的一项：把扫描条目 `source` 复制为 `destination`。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Materialized {
    Dir { destination: String },
    File { source: String, destination: String },
}

/// 一个技能的结论：要么全部链接都能实体化，要么整个技能拒绝迁移。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SkillLinks {
    Materialize(BTreeMap<String, Vec<Materialized>>),
    /// 出问题的链接 → 原因。
    Refuse(BTreeMap<String, String>),
}

#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: u64,
}

fn normalize_absolute(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("//?/")
        .unwrap_or(&path)
        .trim_end_matches('/')
        .to_lowercase()
}

fn is_git(segment: &str) -> bool {
    segment.eq_ignore_ascii_case(".git")
}

fn has_drive(target: &str) -> bool {
    target.as_bytes().get(1) == Some(&b':')
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn outside(target: &str) -> String {
    format!("指向 {target}，在技能目录之外")
}

fn circular(target: &str) -> String {
    format!("指向 {target}，形成循环链接")
}

impl LinkTree {
    pub(crate) fn new(nodes: BTreeMap<String, Node>, hub_roots: &[String]) -> Self {
        let actual = nodes
            .keys()
            .map(|path| (path.to_lowercase(), path.clone()))
            .collect();
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        for path in nodes.keys() {
            children
                .entry(parent(path).to_string())
                .or_default()
                .push(path.clone());
        }
        Self {
            nodes,
            actual,
            children,
            hub_roots: hub_roots
                .iter()
                .map(|root| normalize_absolute(root))
                .collect(),
        }
    }

    fn lookup(&self, path: &str) -> Option<&str> {
        match self.nodes.get_key_value(path) {
            Some((path, _)) => Some(path),
            None => self.actual.get(&path.to_lowercase()).map(String::as_str),
        }
    }

    /// 绝对目标落在旧中枢内时，返回相对旧中枢的部分。
    fn inside_hub(&self, target: &str) -> Option<String> {
        let target = target.replace('\\', "/");
        let target = target.strip_prefix("//?/").unwrap_or(&target);
        let lower = target.to_lowercase();
        self.hub_roots.iter().find_map(|root| {
            let rest = lower.strip_prefix(root.as_str())?;
            // 小写化可能改变个别字符的字节长度，直接用小写结果；查找本来就不区分大小写。
            (rest.is_empty() || rest.starts_with('/')).then(|| rest.to_string())
        })
    }

    /// 逐段解析链接，返回它最终落在的条目；全程只查清单。
    fn resolve(&self, link: &str) -> Result<String, String> {
        let Some(Node::Link { target: original }) = self.nodes.get(link) else {
            return Err("不是链接".to_string());
        };
        let mut segments = link.split('/');
        let root: Vec<String> = segments.by_ref().take(2).map(str::to_string).collect();
        let mut pending: Vec<String> = segments.rev().map(str::to_string).collect();
        let mut current = root.clone();
        let mut hops = 0usize;
        while let Some(segment) = pending.pop() {
            match segment.as_str() {
                "" | "." => continue,
                ".." => {
                    if current.len() == root.len() {
                        return Err(outside(original));
                    }
                    current.pop();
                    continue;
                }
                _ => current.push(segment),
            }
            let Some(path) = self.lookup(&current.join("/")) else {
                return Err(format!("指向 {original}，目标不存在"));
            };
            current = path.split('/').map(str::to_string).collect();
            let Some(Node::Link { target }) = self.nodes.get(path) else {
                continue;
            };
            hops += 1;
            if hops > MAX_HOPS {
                return Err(circular(original));
            }
            current.pop();
            if has_drive(target) || target.starts_with(['/', '\\']) {
                let Some(rest) = self.inside_hub(target) else {
                    return Err(outside(original));
                };
                let mut rest = rest.split('/').filter(|part| !part.is_empty());
                if rest
                    .next()
                    .is_none_or(|skill| skill != root[1].to_lowercase())
                {
                    return Err(outside(original));
                }
                current = root.clone();
                pending.extend(rest.rev().map(str::to_string));
            } else {
                pending.extend(target.split(['/', '\\']).rev().map(str::to_string));
            }
        }
        if current.iter().skip(root.len()).any(|part| is_git(part)) {
            return Err(format!("指向 {original}，位于不迁移的 .git 目录"));
        }
        Ok(current.join("/"))
    }

    fn add_file(
        &self,
        source: &str,
        destination: String,
        budget: &mut Budget,
        out: &mut Vec<Materialized>,
    ) -> Result<(), String> {
        let Some(Node::File { size }) = self.nodes.get(source) else {
            return Err("目标不是普通文件".to_string());
        };
        budget.bytes += size;
        self.charge(budget)?;
        out.push(Materialized::File {
            source: source.to_string(),
            destination,
        });
        Ok(())
    }

    fn charge(&self, budget: &mut Budget) -> Result<(), String> {
        budget.entries += 1;
        if budget.entries > MAX_ENTRIES || budget.bytes > MAX_BYTES {
            return Err(format!(
                "展开后超过 {MAX_ENTRIES} 项或 {} MB",
                MAX_BYTES / 1024 / 1024
            ));
        }
        Ok(())
    }

    /// `active` 是当前展开路径上的全部目录；再次进入其中任何一个就是循环。
    fn copy_dir(
        &self,
        source: &str,
        destination: String,
        active: &mut Vec<String>,
        budget: &mut Budget,
        out: &mut Vec<Materialized>,
    ) -> Result<(), String> {
        if active.iter().any(|dir| dir == source) {
            return Err(circular(source.strip_prefix("hub/").unwrap_or(source)));
        }
        self.charge(budget)?;
        out.push(Materialized::Dir {
            destination: destination.clone(),
        });
        active.push(source.to_string());
        for child in self.children.get(source).into_iter().flatten() {
            let name = child.rsplit('/').next().unwrap_or(child);
            if is_git(name) {
                continue;
            }
            let destination = format!("{destination}/{name}");
            let resolved = match self.nodes.get(child) {
                Some(Node::Link { .. }) => self.resolve(child)?,
                _ => child.clone(),
            };
            match self.nodes.get(&resolved) {
                Some(Node::Dir) => self.copy_dir(&resolved, destination, active, budget, out)?,
                _ => self.add_file(&resolved, destination, budget, out)?,
            }
        }
        active.pop();
        Ok(())
    }

    fn materialize(&self, link: &str, budget: &mut Budget) -> Result<Vec<Materialized>, String> {
        let source = self.resolve(link)?;
        let mut out = Vec::new();
        // 指回技能根目录（或自己的祖先）时，祖先已在 active 中，直接判为循环。
        let mut active = Vec::new();
        let mut ancestor = parent(link);
        while ancestor.contains('/') {
            active.push(ancestor.to_string());
            ancestor = parent(ancestor);
        }
        if matches!(self.nodes.get(&source), Some(Node::Dir)) {
            self.copy_dir(&source, link.to_string(), &mut active, budget, &mut out)?;
        } else {
            self.add_file(&source, link.to_string(), budget, &mut out)?;
        }
        Ok(out)
    }

    /// 逐个技能给出结论；没有链接的技能不出现在结果里。`.git` 内的链接不迁移，也不影响结论。
    pub(crate) fn plan(&self) -> BTreeMap<String, SkillLinks> {
        let mut by_skill: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for (path, node) in &self.nodes {
            if !matches!(node, Node::Link { .. }) {
                continue;
            }
            let mut segments = path.split('/').skip(1);
            let Some(skill) = segments.next() else {
                continue;
            };
            let inside: Vec<&str> = segments.collect();
            if inside.is_empty() || inside.iter().any(|segment| is_git(segment)) {
                continue;
            }
            by_skill.entry(skill.to_string()).or_default().push(path);
        }
        by_skill
            .into_iter()
            .map(|(skill, links)| {
                let mut budget = Budget::default();
                let mut plans = BTreeMap::new();
                let mut refused = BTreeMap::new();
                for link in links {
                    match self.materialize(link, &mut budget) {
                        Ok(plan) => {
                            plans.insert(link.to_string(), plan);
                        }
                        Err(reason) => {
                            refused.insert(link.to_string(), reason);
                        }
                    }
                }
                let outcome = if refused.is_empty() {
                    SkillLinks::Materialize(plans)
                } else {
                    SkillLinks::Refuse(refused)
                };
                (skill, outcome)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = r"C:\Synthetic\Hub";

    fn tree(files: &[&str], links: &[(&str, &str)]) -> LinkTree {
        let mut nodes = BTreeMap::new();
        let mut add = |path: &str, node: Node| {
            let mut dir = parent(path);
            while !dir.is_empty() {
                nodes.entry(dir.to_string()).or_insert(Node::Dir);
                dir = parent(dir);
            }
            nodes.insert(path.to_string(), node);
        };
        for file in files {
            add(file, Node::File { size: 1 });
        }
        for (link, target) in links {
            add(
                link,
                Node::Link {
                    target: target.to_string(),
                },
            );
        }
        nodes.remove("hub");
        LinkTree::new(nodes, &[HUB.to_string()])
    }

    fn files(tree: &LinkTree, link: &str) -> Result<Vec<(String, String)>, String> {
        Ok(tree
            .materialize(link, &mut Budget::default())?
            .into_iter()
            .filter_map(|item| match item {
                Materialized::File {
                    source,
                    destination,
                } => Some((destination, source)),
                Materialized::Dir { .. } => None,
            })
            .collect())
    }

    fn pair(destination: &str, source: &str) -> (String, String) {
        (destination.to_string(), source.to_string())
    }

    #[test]
    fn relative_file_links_resolve_with_either_separator_and_any_case() {
        let tree = tree(
            &["hub/s/docs/guide.md"],
            &[
                ("hub/s/slash", "docs/guide.md"),
                ("hub/s/back", r"docs\guide.md"),
                ("hub/s/case", "Docs/GUIDE.md"),
                ("hub/s/docs/up", "../docs/./guide.md"),
                ("hub/s/chain", "slash"),
            ],
        );
        for link in ["slash", "back", "case", "docs/up", "chain"] {
            let link = format!("hub/s/{link}");
            assert_eq!(
                files(&tree, &link),
                Ok(vec![pair(&link, "hub/s/docs/guide.md")]),
                "{link}"
            );
        }
    }

    #[test]
    fn absolute_targets_count_as_inside_only_under_the_same_skill() {
        let tree = tree(
            &["hub/s/docs/guide.md", "hub/s-evil/x", "hub/other/x"],
            &[
                ("hub/s/abs", r"c:\synthetic\hub\S\Docs"),
                ("hub/s/verbatim", r"\\?\C:\Synthetic\Hub\s\docs\guide.md"),
                ("hub/s/near", r"C:\Synthetic\Hub\s-evil"),
                ("hub/s/sibling", r"C:\Synthetic\Hub\other"),
                ("hub/s/hub", r"C:\Synthetic\Hub"),
                ("hub/s/hub-prefix", r"C:\Synthetic\Hub2\s\docs"),
                ("hub/s/climb", r"C:\Synthetic\Hub\s\..\other"),
                ("hub/s/unc", r"\\server\share\x"),
                ("hub/s/rooted", r"\Windows"),
                ("hub/s/drive-relative", "C:docs"),
                ("hub/s/relative-out", "../other/x"),
                ("hub/s/out-and-back", "../s/docs/guide.md"),
            ],
        );
        assert_eq!(
            files(&tree, "hub/s/abs"),
            Ok(vec![pair("hub/s/abs/guide.md", "hub/s/docs/guide.md")])
        );
        assert_eq!(
            files(&tree, "hub/s/verbatim"),
            Ok(vec![pair("hub/s/verbatim", "hub/s/docs/guide.md")])
        );
        for link in [
            "near",
            "sibling",
            "hub",
            "hub-prefix",
            "climb",
            "unc",
            "rooted",
            "drive-relative",
            "relative-out",
            "out-and-back",
        ] {
            let error = files(&tree, &format!("hub/s/{link}")).unwrap_err();
            assert!(error.contains("技能目录之外"), "{link}：{error}");
        }
    }

    #[test]
    fn every_kind_of_cycle_is_refused() {
        let tree = tree(
            &["hub/s/a/x", "hub/s/b/x", "hub/s/deep/in/x"],
            &[
                ("hub/s/self", "self"),
                ("hub/s/ping", "pong"),
                ("hub/s/pong", "ping"),
                ("hub/s/root", "."),
                ("hub/s/a/to-b", "../b"),
                ("hub/s/b/to-a", "../a"),
                ("hub/s/entry", "a"),
                ("hub/s/jump", "deep/in"),
                ("hub/s/deep/in/up", ".."),
            ],
        );
        for link in [
            "self",
            "ping",
            "pong",
            "root",
            "a/to-b",
            "b/to-a",
            "entry",
            "jump",
            "deep/in/up",
        ] {
            let error = files(&tree, &format!("hub/s/{link}")).unwrap_err();
            assert!(error.contains("循环"), "{link}：{error}");
        }
    }

    #[test]
    fn exponential_expansion_is_refused_instead_of_filling_the_disk() {
        let mut links = Vec::new();
        for level in 0..30 {
            for side in ["l", "r"] {
                links.push((
                    format!("hub/s/d{level}/{side}"),
                    format!("../d{}", level + 1),
                ));
            }
        }
        links.push(("hub/s/top".to_string(), "d0".to_string()));
        let links: Vec<(&str, &str)> = links
            .iter()
            .map(|(link, target)| (link.as_str(), target.as_str()))
            .collect();
        let tree = tree(&["hub/s/d30/x"], &links);
        let error = files(&tree, "hub/s/top").unwrap_err();
        assert!(error.contains("展开后超过"), "{error}");
    }

    #[test]
    fn git_metadata_never_enters_a_revision_through_links() {
        let tree = tree(
            &["hub/s/.git/config", "hub/s/sub/.git/config", "hub/s/sub/x"],
            &[
                ("hub/s/leak", ".git/config"),
                ("hub/s/alias", "sub"),
                ("hub/t/.git/hook", r"C:\elsewhere"),
            ],
        );
        assert!(files(&tree, "hub/s/leak").unwrap_err().contains(".git"));
        assert_eq!(
            files(&tree, "hub/s/alias"),
            Ok(vec![pair("hub/s/alias/x", "hub/s/sub/x")])
        );
        let plan = tree.plan();
        assert!(!plan.contains_key("t"), ".git 内的链接不影响结论：{plan:?}");
        assert!(matches!(plan["s"], SkillLinks::Refuse(_)));
    }

    #[test]
    fn missing_targets_are_refused() {
        let tree = tree(&["hub/s/x"], &[("hub/s/stale", "gone/file")]);
        assert!(files(&tree, "hub/s/stale").unwrap_err().contains("不存在"));
    }
}
