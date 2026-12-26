use std::{
    error::Error,
    ffi::OsStr,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use crate::config::Config;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ShaderSettings {
    gui_scale: u32,
    render_distance: f32,
}

impl From<&Config> for ShaderSettings {
    fn from(config: &Config) -> Self {
        Self {
            gui_scale: config.gui_scale,
            render_distance: config.render_distance,
        }
    }
}

#[derive(Debug)]
pub enum ShaderReloadError {
    Read { path: PathBuf, source: io::Error },
    Gpu(wgpu::Error),
}

impl fmt::Display for ShaderReloadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Gpu(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for ShaderReloadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Gpu(error) => Some(error),
        }
    }
}

pub(super) fn make_shader(
    path: &Path,
    settings: ShaderSettings,
) -> Result<wgpu::ShaderModuleDescriptor<'static>, ShaderReloadError> {
    let mut shader_code = format!(
        "const RENDER_DISTANCE: f32 = {:?};\nconst GUI_SCALE: u32 = {}u;\nconst DIRT1_LAYER: i32 = {};\n",
        settings.render_distance,
        settings.gui_scale,
        super::texture_set::Texture::Dirt1 as i32,
    );
    collect_shader(path, &mut shader_code)?;
    Ok(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(shader_code.into()),
    })
}

fn collect_shader(path: &Path, shader_code: &mut String) -> Result<(), ShaderReloadError> {
    let read_error = |source| ShaderReloadError::Read {
        path: path.to_path_buf(),
        source,
    };
    let mut paths = fs::read_dir(path)
        .map_err(read_error)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(read_error)?;
    paths.sort_unstable();

    for path in paths {
        let read_error = |source| ShaderReloadError::Read {
            path: path.clone(),
            source,
        };
        let metadata = fs::metadata(&path).map_err(read_error)?;
        if metadata.is_dir() {
            if path.file_name() != Some(OsStr::new("target")) {
                collect_shader(&path, shader_code)?;
            }
        } else if path.extension() == Some(OsStr::new("wgsl")) {
            shader_code.push_str(&fs::read_to_string(&path).map_err(read_error)?);
            shader_code.push('\n');
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader_directory() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../shader")
    }

    #[test]
    fn loads_nested_wgsl_helpers() {
        let root = shader_directory();
        let helper = fs::read_to_string(root.join("helpers/sdfs.wgsl")).unwrap();
        let shader = make_shader(
            &root,
            ShaderSettings {
                gui_scale: 4,
                render_distance: 7500.5,
            },
        )
        .unwrap();
        let wgpu::ShaderSource::Wgsl(source) = shader.source else {
            panic!("expected WGSL source");
        };

        assert!(!helper.is_empty());
        assert!(source.starts_with("const RENDER_DISTANCE: f32 = 7500.5;\n"));
        assert!(source.contains(&helper));
        assert!(source.contains("fn vs_main"));
    }

    #[test]
    fn reports_the_missing_directory() {
        let path = shader_directory().join("missing-shader-directory");
        let Err(ShaderReloadError::Read {
            path: reported_path,
            source,
        }) = make_shader(
            &path,
            ShaderSettings {
                gui_scale: 4,
                render_distance: 7500.0,
            },
        )
        else {
            panic!("expected a shader read error");
        };

        assert_eq!(reported_path, path);
        assert_eq!(source.kind(), io::ErrorKind::NotFound);
    }
}
