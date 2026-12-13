//! 拆分护栏的源码扫描器（仅测试用）。
//!
//! - 只收集从根文件出发、经 `mod x;` / `#[path = "..."] mod x;` 声明可达的文件；
//!   目录里没被声明的 `.rs` 不算（未编译的代码不该让护栏通过）。
//! - 剔除注释（含文档注释、嵌套块注释；字符串/字符字面量里的 `//` 不受影响），
//!   再用 `syn` 解析，按字节区间剔除所有 `#[cfg(test)]`（及 `cfg(all(test, ..))`）项：
//!   任意名字的测试模块、impl 内的测试函数都算。测试项之后的生产代码照常保留。
//! - 不处理 `include!`：生产代码里没有；测试模块里的 `include!` 随测试模块一起剔除。
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::Visit;

/// 一个可达源文件的生产代码视图。
pub(super) struct ScannedModule {
    pub(super) path: PathBuf,
    /// 相对根模块的模块路径（根为空）。
    pub(super) module_path: Vec<String>,
    /// 去掉注释和 `#[cfg(test)]` 项后的源码（保留原排版，行尾空白已裁掉）。
    pub(super) production: String,
    /// `production` 的 AST。
    pub(super) ast: syn::File,
}

/// 从 `root` 出发扫描整棵模块树，按声明顺序（深度优先）返回。
pub(super) fn scan_module_tree(root: &Path) -> Vec<ScannedModule> {
    let mut out = Vec::new();
    scan_file(root, Vec::new(), child_dir_of(root, false), &mut out);
    out
}

/// 从 `root` 出发经模块声明可达的**全部**文件，含 `#[cfg(test)]` 模块载入的文件
/// （只去注释、不剔测试项）。用来区分「测试专用文件」与「目录里没被声明的游离文件」。
pub(super) fn declared_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_declared(root, child_dir_of(root, false), &mut out);
    out
}

fn walk_declared(path: &Path, child_dir: PathBuf, out: &mut Vec<PathBuf>) {
    let source = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
        .replace("\r\n", "\n");
    let ast = syn::parse_file(&blank_comments(&source))
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    let file_dir = path
        .parent()
        .expect("source file has a parent dir")
        .to_path_buf();
    let mut children = Vec::new();
    collect_mod_decls(&ast.items, &file_dir, &child_dir, false, &[], &mut children);
    out.push(path.to_path_buf());
    for (child, _, by_path_attr) in children {
        let grandchild_dir = child_dir_of(&child, by_path_attr);
        walk_declared(&child, grandchild_dir, out);
    }
}

/// 文件内 `mod x;` 的查找目录：`mod.rs`/`lib.rs`/`main.rs` 与 `#[path]` 载入的文件
/// 是目录所有者（同目录）；其余 `foo.rs` 查 `foo/`。
fn child_dir_of(file: &Path, loaded_by_path_attr: bool) -> PathBuf {
    let dir = file.parent().expect("source file has a parent dir");
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if loaded_by_path_attr || matches!(stem, "mod" | "lib" | "main") {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    }
}

fn scan_file(
    path: &Path,
    module_path: Vec<String>,
    child_dir: PathBuf,
    out: &mut Vec<ScannedModule>,
) {
    let source = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
        .replace("\r\n", "\n");
    let production = production_source(&source)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    let ast = syn::parse_file(&production)
        .unwrap_or_else(|error| panic!("reparse {}: {error}", path.display()));
    let file_dir = path
        .parent()
        .expect("source file has a parent dir")
        .to_path_buf();
    let mut children = Vec::new();
    collect_mod_decls(
        &ast.items,
        &file_dir,
        &child_dir,
        false,
        &module_path,
        &mut children,
    );
    out.push(ScannedModule {
        path: path.to_path_buf(),
        module_path,
        production,
        ast,
    });
    for (child, child_module_path, by_path_attr) in children {
        let grandchild_dir = child_dir_of(&child, by_path_attr);
        scan_file(&child, child_module_path, grandchild_dir, out);
    }
}

fn path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| match &attr.meta {
        syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(lit),
                ..
            }) => Some(lit.value()),
            _ => None,
        },
        _ => None,
    })
}

fn collect_mod_decls(
    items: &[syn::Item],
    file_dir: &Path,
    base_dir: &Path,
    inside_inline: bool,
    module_path: &[String],
    out: &mut Vec<(PathBuf, Vec<String>, bool)>,
) {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };
        let name = module.ident.to_string();
        let mut child_module_path = module_path.to_vec();
        child_module_path.push(name.clone());
        if let Some((_, inner)) = &module.content {
            collect_mod_decls(
                inner,
                file_dir,
                &base_dir.join(&name),
                true,
                &child_module_path,
                out,
            );
            continue;
        }
        if let Some(relative) = path_attr(&module.attrs) {
            // 引用规则：内联模块外的 #[path] 相对当前文件所在目录。
            let dir = if inside_inline { base_dir } else { file_dir };
            out.push((dir.join(relative), child_module_path, true));
            continue;
        }
        let flat = base_dir.join(format!("{name}.rs"));
        let nested = base_dir.join(&name).join("mod.rs");
        let file = if flat.is_file() {
            flat
        } else if nested.is_file() {
            nested
        } else {
            panic!(
                "mod {name}; 找不到文件（{} / {}）",
                flat.display(),
                nested.display()
            )
        };
        out.push((file, child_module_path, false));
    }
}

// ============ 注释与测试项剔除 ============

/// 去注释 + 剔除 `#[cfg(test)]` 项，返回可再次解析的生产源码。
pub(super) fn production_source(source: &str) -> syn::Result<String> {
    let mut text = blank_comments(source).into_bytes();
    let ast = syn::parse_file(std::str::from_utf8(&text).expect("utf8"))?;
    let mut ranges = Vec::new();
    collect_test_item_ranges(&ast.items, &mut ranges);
    for range in ranges {
        blank(&mut text, range.start, range.end);
    }
    let text = String::from_utf8(text).expect("blanking keeps whole chars");
    let mut trimmed: String = text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    trimmed.push('\n');
    Ok(trimmed)
}

/// 把 `[start, end)` 内除换行外的字节换成空格（区间两端都在 ASCII 边界上，UTF-8 仍合法）。
fn blank(bytes: &mut [u8], start: usize, end: usize) {
    for byte in &mut bytes[start..end] {
        if *byte != b'\n' {
            *byte = b' ';
        }
    }
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 字节偏移不变地抹掉 `//` 行注释与（可嵌套的）`/* */` 块注释；
/// 跳过字符串、原始字符串、字符字面量，区分字符字面量与生命周期。
pub(super) fn blank_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = bytes.to_vec();
    let len = bytes.len();
    let at = |index: usize| bytes.get(index).copied();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'/' if at(i + 1) == Some(b'/') => {
                let end = bytes[i..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(len, |offset| i + offset);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if at(i + 1) == Some(b'*') => {
                let mut depth = 1;
                let mut j = i + 2;
                while j < len && depth > 0 {
                    if bytes[j] == b'/' && at(j + 1) == Some(b'*') {
                        depth += 1;
                        j += 2;
                    } else if bytes[j] == b'*' && at(j + 1) == Some(b'/') {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                blank(&mut out, i, j);
                i = j;
            }
            b'r' if raw_string_prefix_ok(bytes, i) => {
                let mut j = i + 1;
                while at(j) == Some(b'#') {
                    j += 1;
                }
                let hashes = j - i - 1;
                if at(j) != Some(b'"') {
                    i += 1;
                    continue;
                }
                j += 1;
                loop {
                    match at(j) {
                        None => break,
                        Some(b'"')
                            if bytes[j + 1..].len() >= hashes
                                && bytes[j + 1..j + 1 + hashes].iter().all(|&b| b == b'#') =>
                        {
                            j += 1 + hashes;
                            break;
                        }
                        Some(_) => j += 1,
                    }
                }
                i = j;
            }
            b'"' => {
                let mut j = i + 1;
                while j < len {
                    match bytes[j] {
                        b'\\' => j += 2,
                        b'"' => break,
                        _ => j += 1,
                    }
                }
                i = j + 1;
            }
            b'\'' => {
                if at(i + 1) == Some(b'\\') {
                    // 转义字符字面量：'\n'、'\''、'\u{..}'
                    let mut j = i + 3;
                    while j < len && bytes[j] != b'\'' {
                        j += 1;
                    }
                    i = j + 1;
                } else {
                    let width = match at(i + 1) {
                        Some(b) if b < 0x80 => 1,
                        Some(b) if b < 0xE0 => 2,
                        Some(b) if b < 0xF0 => 3,
                        Some(_) => 4,
                        None => 0,
                    };
                    if width > 0 && at(i + 1 + width) == Some(b'\'') {
                        i += 2 + width;
                    } else {
                        i += 1; // 生命周期 / 标签
                    }
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).expect("blanking keeps whole chars")
}

/// `r"`/`r#"` 只有在不是标识符中间时才是原始字符串（允许 `br"`、`cr"` 前缀）。
fn raw_string_prefix_ok(bytes: &[u8], i: usize) -> bool {
    let Some(prev) = i.checked_sub(1).map(|p| bytes[p]) else {
        return true;
    };
    if !is_ident_byte(prev) {
        return true;
    }
    matches!(prev, b'b' | b'c') && (i < 2 || !is_ident_byte(bytes[i - 2]))
}

/// `#[cfg(test)]` 或 `#[cfg(all(.., test, ..))]`；`any`/`not` 不算测试专用。
pub(super) fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    fn meta_is_test(meta: &syn::Meta) -> bool {
        match meta {
            syn::Meta::Path(path) => path.is_ident("test"),
            syn::Meta::List(list) if list.path.is_ident("all") => list
                .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                .is_ok_and(|nested| nested.iter().any(meta_is_test)),
            _ => false,
        }
    }
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Meta>()
                .is_ok_and(|meta| meta_is_test(&meta))
    })
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    use syn::Item::*;
    match item {
        Const(i) => &i.attrs,
        Enum(i) => &i.attrs,
        ExternCrate(i) => &i.attrs,
        Fn(i) => &i.attrs,
        ForeignMod(i) => &i.attrs,
        Impl(i) => &i.attrs,
        Macro(i) => &i.attrs,
        Mod(i) => &i.attrs,
        Static(i) => &i.attrs,
        Struct(i) => &i.attrs,
        Trait(i) => &i.attrs,
        TraitAlias(i) => &i.attrs,
        Type(i) => &i.attrs,
        Union(i) => &i.attrs,
        Use(i) => &i.attrs,
        _ => &[],
    }
}

fn collect_test_item_ranges(items: &[syn::Item], out: &mut Vec<std::ops::Range<usize>>) {
    for item in items {
        if is_cfg_test(item_attrs(item)) {
            out.push(item.span().byte_range());
            continue;
        }
        match item {
            syn::Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    collect_test_item_ranges(inner, out);
                }
            }
            syn::Item::Impl(block) => {
                for inner in &block.items {
                    let attrs: &[syn::Attribute] = match inner {
                        syn::ImplItem::Const(i) => &i.attrs,
                        syn::ImplItem::Fn(i) => &i.attrs,
                        syn::ImplItem::Type(i) => &i.attrs,
                        syn::ImplItem::Macro(i) => &i.attrs,
                        _ => &[],
                    };
                    if is_cfg_test(attrs) {
                        out.push(inner.span().byte_range());
                    }
                }
            }
            syn::Item::Trait(block) => {
                for inner in &block.items {
                    let attrs: &[syn::Attribute] = match inner {
                        syn::TraitItem::Const(i) => &i.attrs,
                        syn::TraitItem::Fn(i) => &i.attrs,
                        syn::TraitItem::Type(i) => &i.attrs,
                        syn::TraitItem::Macro(i) => &i.attrs,
                        _ => &[],
                    };
                    if is_cfg_test(attrs) {
                        out.push(inner.span().byte_range());
                    }
                }
            }
            _ => {}
        }
    }
}

// ============ 字符串常量表 ============

/// `模块路径::常量名` → 字符串值（只收 `const X: &str = "..."`，含内联子模块）。
pub(super) fn string_consts(modules: &[ScannedModule]) -> BTreeMap<String, String> {
    fn walk(items: &[syn::Item], module_path: &[String], out: &mut BTreeMap<String, String>) {
        for item in items {
            match item {
                syn::Item::Const(constant) => {
                    if let syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit),
                        ..
                    }) = constant.expr.as_ref()
                    {
                        let mut key = module_path.to_vec();
                        key.push(constant.ident.to_string());
                        out.insert(key.join("::"), lit.value());
                    }
                }
                syn::Item::Mod(module) => {
                    if let Some((_, inner)) = &module.content {
                        let mut child = module_path.to_vec();
                        child.push(module.ident.to_string());
                        walk(inner, &child, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    for module in modules {
        walk(&module.ast.items, &module.module_path, &mut out);
    }
    out
}

/// 把在 `in_module` 里出现的常量路径解析成相对根模块的全限定名。
/// 支持 `self::`、`super::`、`crate::<crate_root>::`、相对子模块路径和同模块裸名；
/// `use` 导入的别名不解析（解析不了时返回原文，由调用方判失败）。
pub(super) fn qualify_path(
    in_module: &[String],
    path: &syn::Path,
    crate_root: &[&str],
) -> Result<Vec<String>, String> {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let text = segments.join("::");
    let mut base = in_module.to_vec();
    let mut rest = segments.as_slice();
    match rest.first().map(String::as_str) {
        Some("crate") => {
            let tail = &rest[1..];
            if tail.len() < crate_root.len() || tail[..crate_root.len()] != *crate_root {
                return Err(text);
            }
            base.clear();
            rest = &tail[crate_root.len()..];
        }
        Some("self") => rest = &rest[1..],
        Some("super") => {
            while rest.first().map(String::as_str) == Some("super") {
                if base.pop().is_none() {
                    return Err(text);
                }
                rest = &rest[1..];
            }
        }
        _ => {}
    }
    base.extend(rest.iter().cloned());
    Ok(base)
}

// ============ REST 路由与 #[tool] 声明 ============

/// `.route(..)` / `.nest_service(..)` 调用的第一个参数。
pub(super) enum PathArg {
    Literal(String),
    Path(syn::Path),
    Other(String),
}

pub(super) struct RouteCall {
    pub(super) module_path: Vec<String>,
    /// `route` 或 `nest_service`。
    pub(super) call: String,
    pub(super) path: PathArg,
    /// `route` 第二个参数里的 HTTP 方法（大写，按出现顺序）；无法识别记 `?`。
    pub(super) methods: Vec<String>,
}

const HTTP_METHODS: &[&str] = &[
    "get", "post", "put", "delete", "patch", "head", "options", "trace", "any",
];

fn http_methods(expr: &syn::Expr) -> Vec<String> {
    match expr {
        syn::Expr::Call(call) => match call.func.as_ref() {
            syn::Expr::Path(path) => {
                let name = path
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                if HTTP_METHODS.contains(&name.as_str()) {
                    vec![name.to_uppercase()]
                } else {
                    vec!["?".to_string()]
                }
            }
            _ => vec!["?".to_string()],
        },
        syn::Expr::MethodCall(call) if HTTP_METHODS.contains(&call.method.to_string().as_str()) => {
            let mut methods = http_methods(&call.receiver);
            methods.push(call.method.to_string().to_uppercase());
            methods
        }
        _ => vec!["?".to_string()],
    }
}

/// 所有可达生产代码里的 `.route(..)` / `.nest_service(..)` 调用（AST 级，跨行写法、
/// 注释掉的调用、测试代码都正确处理）。
pub(super) fn route_calls(modules: &[ScannedModule]) -> Vec<RouteCall> {
    struct Collector<'a> {
        module_path: &'a [String],
        out: Vec<RouteCall>,
    }
    impl<'ast> Visit<'ast> for Collector<'_> {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            let name = call.method.to_string();
            if name == "route" || name == "nest_service" {
                let path = match call.args.first() {
                    Some(syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit),
                        ..
                    })) => PathArg::Literal(lit.value()),
                    Some(syn::Expr::Path(path)) => PathArg::Path(path.path.clone()),
                    Some(other) => PathArg::Other(describe_expr(other)),
                    None => PathArg::Other(String::new()),
                };
                let methods = if name == "route" {
                    call.args
                        .iter()
                        .nth(1)
                        .map(http_methods)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                self.out.push(RouteCall {
                    module_path: self.module_path.to_vec(),
                    call: name,
                    path,
                    methods,
                });
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut out = Vec::new();
    for module in modules {
        let mut collector = Collector {
            module_path: &module.module_path,
            out: Vec::new(),
        };
        collector.visit_file(&module.ast);
        out.extend(collector.out);
    }
    out
}

fn describe_expr(expr: &syn::Expr) -> String {
    let span = expr.span();
    format!("<non-path expr at {:?}>", span.start())
}

/// 每个 `#[tool_router(router = X)]` impl 块里声明的工具名（`#[tool(name = "..")]` 优先，
/// 否则函数名），按声明顺序；router 缺省名为 `tool_router`。
pub(super) fn declared_tools(modules: &[ScannedModule]) -> BTreeMap<String, Vec<String>> {
    fn attr_string_arg(attr: &syn::Attribute, key: &str) -> Option<String> {
        let syn::Meta::List(_) = &attr.meta else {
            return None;
        };
        let mut found = None;
        attr.parse_nested_meta(|meta| {
            let value: syn::Expr = meta.value()?.parse()?;
            if meta.path.is_ident(key) {
                found = Some(match value {
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit),
                        ..
                    }) => lit.value(),
                    syn::Expr::Path(path) => path
                        .path
                        .segments
                        .last()
                        .map(|s| s.ident.to_string())
                        .unwrap_or_default(),
                    _ => String::new(),
                });
            }
            Ok(())
        })
        .unwrap_or_else(|error| {
            panic!(
                "parse #[{}] args: {error}",
                attr.path()
                    .get_ident()
                    .map(|i| i.to_string())
                    .unwrap_or_default()
            )
        });
        found
    }
    struct Collector {
        out: BTreeMap<String, Vec<String>>,
    }
    impl<'ast> Visit<'ast> for Collector {
        fn visit_item_impl(&mut self, block: &'ast syn::ItemImpl) {
            if let Some(attr) = block
                .attrs
                .iter()
                .find(|a| a.path().is_ident("tool_router"))
            {
                let router =
                    attr_string_arg(attr, "router").unwrap_or_else(|| "tool_router".to_string());
                let names = self.out.entry(router).or_default();
                for item in &block.items {
                    let syn::ImplItem::Fn(function) = item else {
                        continue;
                    };
                    let Some(tool) = function.attrs.iter().find(|a| a.path().is_ident("tool"))
                    else {
                        continue;
                    };
                    let name = attr_string_arg(tool, "name")
                        .unwrap_or_else(|| function.sig.ident.to_string());
                    names.push(name);
                }
            }
            syn::visit::visit_item_impl(self, block);
        }
    }
    let mut collector = Collector {
        out: BTreeMap::new(),
    };
    for module in modules {
        collector.visit_file(&module.ast);
    }
    collector.out
}
