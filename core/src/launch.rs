//! Build the JVM + game argument vector for a resolved version.
use crate::manifest::{rules_allow, Arg, ArgValue, Target, VersionJson};
use crate::perf::Tuning;
use std::collections::HashMap;
use std::path::Path;

pub struct Account {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    /// "msa", "mojang" or "legacy" (offline).
    pub user_type: String,
}

pub struct LaunchCtx<'a> {
    pub version: &'a VersionJson,
    pub game_dir: &'a Path,
    pub assets_dir: &'a Path,
    pub libraries_dir: &'a Path,
    pub natives_dir: &'a Path,
    pub client_jar: &'a Path,
    pub account: &'a Account,
    pub tuning: &'a Tuning,
    pub width: u32,
    pub height: u32,
}

fn expand(s: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        match rest[i..].find('}') {
            Some(j) => {
                let key = &rest[i + 2..i + j];
                out.push_str(vars.get(key).map_or("", |v| v.as_str()));
                rest = &rest[i + j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

fn collect(args: &[Arg], t: &Target, vars: &HashMap<&str, String>, out: &mut Vec<String>) {
    for a in args {
        match a {
            Arg::Plain(s) => out.push(expand(s, vars)),
            Arg::Ruled { rules, value } => {
                if rules_allow(rules, t) {
                    match value {
                        ArgValue::One(s) => out.push(expand(s, vars)),
                        ArgValue::Many(v) => out.extend(v.iter().map(|s| expand(s, vars))),
                    }
                }
            }
        }
    }
}

pub fn build_args(ctx: &LaunchCtx, java_exe: &str) -> Vec<String> {
    let t = Target::ANDROID_ARM64;
    let sep = ":";
    let mut cp: Vec<String> = ctx
        .version
        .active_artifacts(&t)
        .iter()
        .filter(|a| !a.path.is_empty())
        .map(|a| ctx.libraries_dir.join(&a.path).display().to_string())
        .collect();
    cp.push(ctx.client_jar.display().to_string());

    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("auth_player_name", ctx.account.username.clone());
    vars.insert("auth_uuid", ctx.account.uuid.clone());
    vars.insert("auth_access_token", ctx.account.access_token.clone());
    vars.insert("auth_session", ctx.account.access_token.clone());
    vars.insert("user_type", ctx.account.user_type.clone());
    vars.insert("clientid", String::new());
    vars.insert("auth_xuid", String::new());
    vars.insert("version_name", ctx.version.id.clone());
    vars.insert("version_type", "release".into());
    vars.insert("game_directory", ctx.game_dir.display().to_string());
    vars.insert("assets_root", ctx.assets_dir.display().to_string());
    vars.insert("game_assets", ctx.assets_dir.display().to_string());
    vars.insert("assets_index_name", ctx.version.asset_index.id.clone());
    vars.insert("natives_directory", ctx.natives_dir.display().to_string());
    vars.insert("launcher_name", "swift-mobile".into());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    vars.insert("classpath", cp.join(sep));
    vars.insert("classpath_separator", sep.into());
    vars.insert("library_directory", ctx.libraries_dir.display().to_string());
    vars.insert("resolution_width", ctx.width.to_string());
    vars.insert("resolution_height", ctx.height.to_string());

    let mut out = vec![java_exe.to_string()];
    out.extend(ctx.tuning.jvm_flags.iter().cloned());

    match &ctx.version.arguments {
        Some(a) => {
            let mut jvm = Vec::new();
            collect(&a.jvm, &t, &vars, &mut jvm);
            out.extend(jvm);
            out.push(ctx.version.main_class.clone());
            collect(&a.game, &t, &vars, &mut out);
        }
        None => {
            // Pre-1.13 JSON.
            out.push(format!("-Djava.library.path={}", ctx.natives_dir.display()));
            out.push("-cp".into());
            out.push(cp.join(sep));
            out.push(ctx.version.main_class.clone());
            if let Some(m) = &ctx.version.legacy_arguments {
                out.extend(m.split_whitespace().map(|s| expand(s, &vars)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expands_vars() {
        let mut v = HashMap::new();
        v.insert("a", "X".to_string());
        assert_eq!(expand("p=${a}/${missing}/z", &v), "p=X//z");
        assert_eq!(expand("no close ${a", &v), "no close ${a");
    }
}
