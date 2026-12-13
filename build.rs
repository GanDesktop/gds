#[cfg(feature = "ui")]
mod metadata {
    use std::{
        collections::BTreeMap, env, error::Error, fmt::Write as _, fs, path::PathBuf,
        process::Command,
    };

    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Manifest {
        package: Package,
        bin: Vec<Binary>,
        #[serde(default)]
        example: Vec<Binary>,
    }

    #[derive(Deserialize)]
    struct Binary {
        name: String,
    }

    #[derive(Deserialize)]
    struct Package {
        authors: Vec<String>,
        metadata: Metadata,
    }

    #[derive(Deserialize)]
    struct Metadata {
        gds: Suite,
    }

    #[derive(Deserialize)]
    struct Suite {
        about: About,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "kebab-case")]
    struct About {
        feedback: String,
        license_file: PathBuf,
        credits: Vec<Credit>,
        applications: BTreeMap<String, Application>,
    }

    #[derive(Deserialize)]
    struct Application {
        name: String,
        icon: String,
    }

    #[derive(Deserialize)]
    struct Credit {
        name: String,
        website: String,
    }

    pub(super) struct Build;

    impl Build {
        pub(super) fn write() -> Result<(), Box<dyn Error>> {
            let manifest: Manifest = toml::from_str(&fs::read_to_string("Cargo.toml")?)?;
            let about = &manifest.package.metadata.gds.about;
            let tag = Self::tag()?;
            println!("cargo:rustc-env=GDS_BUILD_TAG={tag}");
            let mut output = format!(
                "const LICENSE_TEXT: &str = {:?};\npub static APPLICATIONS: &[Application] = &[\n",
                Self::asset(&about.license_file)?
            );
            let mut icon_assets: BTreeMap<String, Option<String>> = BTreeMap::new();
            for (binary, app) in &about.applications {
                if !manifest.bin.iter().any(|target| &target.name == binary)
                    && !manifest.example.iter().any(|target| &target.name == binary)
                {
                    return Err(format!(
                        "About metadata references unknown binary or example {binary}"
                    )
                    .into());
                }
                let solid_path = PathBuf::from(&app.icon);
                if !solid_path.exists() {
                    return Err(format!(
                        "About metadata references missing icon asset {}",
                        app.icon
                    )
                    .into());
                }
                println!("cargo:rerun-if-changed={}", app.icon);
                let desktop_icon = app
                    .icon
                    .strip_suffix("icon-solid.svg")
                    .map(|prefix| format!("{prefix}icon-desktop.svg"))
                    .filter(|candidate| PathBuf::from(candidate).exists());
                if let Some(desktop) = &desktop_icon {
                    println!("cargo:rerun-if-changed={desktop}");
                }
                icon_assets.insert(app.icon.clone(), desktop_icon);
                writeln!(
                    output,
                    "Application {{ binary: {:?}, name: {:?}, icon: {:?},",
                    binary, app.name, app.icon
                )?;
                writeln!(
                    output,
                    "version: env!(\"CARGO_PKG_VERSION\"), build_tag: env!(\"GDS_BUILD_TAG\"),"
                )?;
                writeln!(
                    output,
                    "website: env!(\"CARGO_PKG_HOMEPAGE\"), feedback: {:?},",
                    about.feedback
                )?;
                writeln!(
                    output,
                    "license: env!(\"CARGO_PKG_LICENSE\"), license_text: LICENSE_TEXT,"
                )?;
                writeln!(
                    output,
                    "authors: &{:?}, credits: &[",
                    manifest.package.authors
                )?;
                for credit in &about.credits {
                    writeln!(
                        output,
                        "Credit {{ name: {:?}, website: {:?} }},",
                        credit.name, credit.website
                    )?;
                }
                output.push_str("] },\n");
            }
            output.push_str("];\n\n");
            output.push_str(
                "const fn generated_artwork_svg(icon: &str) -> Option<&'static str> {\n    match icon.as_bytes() {\n",
            );
            for icon in icon_assets.keys() {
                writeln!(
                    output,
                    "        b{:?} => Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {:?}))),",
                    icon, icon
                )?;
            }
            output.push_str("        _ => None,\n    }\n}\n\n");
            output.push_str(
                "const fn generated_desktop_icon_svg(icon: &str) -> Option<&'static str> {\n    match icon.as_bytes() {\n",
            );
            for (icon, desktop) in &icon_assets {
                if let Some(desktop) = desktop {
                    writeln!(
                        output,
                        "        b{:?} => Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {:?}))),",
                        icon, desktop
                    )?;
                }
            }
            output.push_str("        _ => None,\n    }\n}\n");
            fs::write(
                PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo OUT_DIR is missing")?)
                    .join("about.rs"),
                output,
            )?;
            Ok(())
        }

        fn asset(path: &PathBuf) -> Result<String, std::io::Error> {
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read_to_string(path)
        }

        fn git(arguments: &[&str]) -> Option<String> {
            let output = Command::new("git").args(arguments).output().ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        }

        fn tag() -> Result<String, Box<dyn Error>> {
            let tag = match env::var("GDS_BUILD_TAG") {
                Ok(tag) => tag,
                Err(env::VarError::NotPresent) => {
                    for reference in ["HEAD", "refs", "packed-refs"] {
                        if let Some(path) = Self::git(&["rev-parse", "--git-path", reference])
                            && PathBuf::from(&path).exists()
                        {
                            println!("cargo:rerun-if-changed={path}");
                        }
                    }
                    Self::git(&["rev-parse", "HEAD"]).unwrap_or_else(|| {
                        println!("cargo:warning=Git revision unavailable; set GDS_BUILD_TAG for source archives");
                        "unknown".into()
                    })
                }
                Err(error) => return Err(error.into()),
            };
            let base = if tag == "unknown" {
                tag
            } else {
                if tag.len() < 7 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err("GDS_BUILD_TAG must be a Git commit hash".into());
                }
                tag.chars().take(9).collect()
            };
            Ok(match env::var("PROFILE").ok().as_deref() {
                Some("release") => base,
                Some(profile) if !profile.is_empty() => format!("{base}-{profile}"),
                _ => format!("{base}-debug"),
            })
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=GDS_BUILD_TAG");
    #[cfg(feature = "ui")]
    metadata::Build::write().expect("generate application metadata");
}
