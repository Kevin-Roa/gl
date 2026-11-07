use gl_core::{Error, LaunchSpec, Result};
use gl_platform::SpawnSpec;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CompatLayer {
    #[default]
    None,
    /// `path` is the `proton` script.
    Proton {
        path: PathBuf,
        prefix: PathBuf,
    },
    Wine {
        prefix: PathBuf,
    },
    CrossOver {
        bottle: String,
    },
}

/// Effective options after layering global, platform and per-game settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaunchOptions {
    pub extra_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub compat: CompatLayer,
}

const CROSSOVER_WINE: &str =
    "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine";

/// Turn an `Exe` spec plus options into a concrete command, applying the compat layer.
pub fn build_spawn_spec(spec: &LaunchSpec, opts: &LaunchOptions) -> Result<SpawnSpec> {
    let LaunchSpec::Exe {
        path,
        args,
        cwd,
        env,
    } = spec
    else {
        return Err(Error::Unsupported("only Exe specs build a command".into()));
    };
    let mut full_args = args.clone();
    full_args.extend(opts.extra_args.iter().cloned());
    let mut env = env.clone();
    env.extend(opts.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let exe = path.to_string_lossy().into_owned();

    let (program, args) = match &opts.compat {
        CompatLayer::None => (path.clone(), full_args),
        CompatLayer::Proton {
            path: proton,
            prefix,
        } => {
            env.insert(
                "STEAM_COMPAT_DATA_PATH".into(),
                prefix.to_string_lossy().into_owned(),
            );
            if let Some(dir) = path.parent() {
                env.entry("STEAM_COMPAT_INSTALL_PATH".into())
                    .or_insert_with(|| dir.to_string_lossy().into_owned());
            }
            let mut a = vec!["run".to_string(), exe];
            a.extend(full_args);
            (proton.clone(), a)
        }
        CompatLayer::Wine { prefix } => {
            env.insert("WINEPREFIX".into(), prefix.to_string_lossy().into_owned());
            let mut a = vec![exe];
            a.extend(full_args);
            (PathBuf::from("wine"), a)
        }
        CompatLayer::CrossOver { bottle } => {
            let mut a = vec!["--bottle".to_string(), bottle.clone(), exe];
            a.extend(full_args);
            (PathBuf::from(CROSSOVER_WINE), a)
        }
    };
    Ok(SpawnSpec {
        program,
        args,
        cwd: opts.cwd.clone().or_else(|| cwd.clone()),
        env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe() -> LaunchSpec {
        LaunchSpec::Exe {
            path: "/g/game.exe".into(),
            args: vec!["-fullscreen".into()],
            cwd: Some("/g".into()),
            env: [
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "1".to_string()),
            ]
            .into(),
        }
    }

    #[test]
    fn plain_merges_args_env_cwd() {
        let o = LaunchOptions {
            extra_args: vec!["-w".into()],
            env: [("B".to_string(), "2".to_string())].into(),
            cwd: Some("/other".into()),
            ..Default::default()
        };
        let s = build_spawn_spec(&exe(), &o).unwrap();
        assert_eq!(s.program, PathBuf::from("/g/game.exe"));
        assert_eq!(s.args, vec!["-fullscreen", "-w"]);
        assert_eq!(s.env["A"], "1");
        assert_eq!(s.env["B"], "2");
        assert_eq!(s.cwd, Some("/other".into()));
    }

    #[test]
    fn proton_wraps_with_run() {
        let o = LaunchOptions {
            compat: CompatLayer::Proton {
                path: "/p/proton".into(),
                prefix: "/pfx".into(),
            },
            ..Default::default()
        };
        let s = build_spawn_spec(&exe(), &o).unwrap();
        assert_eq!(s.program, PathBuf::from("/p/proton"));
        assert_eq!(s.args, vec!["run", "/g/game.exe", "-fullscreen"]);
        assert_eq!(s.env["STEAM_COMPAT_DATA_PATH"], "/pfx");
        assert_eq!(s.cwd, Some("/g".into()));
    }

    #[test]
    fn wine_and_crossover() {
        let w = LaunchOptions {
            compat: CompatLayer::Wine {
                prefix: "/w".into(),
            },
            ..Default::default()
        };
        let s = build_spawn_spec(&exe(), &w).unwrap();
        assert_eq!(
            (s.program, s.env["WINEPREFIX"].as_str()),
            (PathBuf::from("wine"), "/w")
        );
        assert_eq!(s.args[0], "/g/game.exe");

        let c = LaunchOptions {
            compat: CompatLayer::CrossOver {
                bottle: "Steam".into(),
            },
            ..Default::default()
        };
        let s = build_spawn_spec(&exe(), &c).unwrap();
        assert_eq!(&s.args[..3], ["--bottle", "Steam", "/g/game.exe"]);
    }

    #[test]
    fn non_exe_rejected() {
        assert!(build_spawn_spec(&LaunchSpec::Provider, &LaunchOptions::default()).is_err());
    }
}
