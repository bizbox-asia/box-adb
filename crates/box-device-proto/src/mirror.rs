//! Video source and display options shared by the mirror CLI and the Android agent.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoSource {
    #[default]
    Display,
    Camera,
}

impl VideoSource {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "display" => Ok(Self::Display),
            "camera" => Ok(Self::Camera),
            other => Err(format!(
                "invalid video source {other:?}: expected display or camera"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Camera => "camera",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraFacing {
    Front,
    Back,
    External,
}

impl CameraFacing {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "front" => Ok(Self::Front),
            "back" => Ok(Self::Back),
            "external" => Ok(Self::External),
            other => Err(format!(
                "invalid camera facing {other:?}: expected front, back or external"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::External => "external",
        }
    }

    /// Android `CameraCharacteristics.LENS_FACING_*` constant.
    pub fn lens_facing(self) -> i32 {
        match self {
            Self::Front => 0,
            Self::Back => 1,
            Self::External => 2,
        }
    }
}

/// Parse a `WIDTHxHEIGHT` size.
pub fn parse_video_size(raw: &str) -> Result<(u32, u32), String> {
    let raw = raw.trim();
    let (width_raw, height_raw) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| format!("invalid size {raw:?}: expected WIDTHxHEIGHT"))?;
    let parse_part = |part: &str| -> Result<u32, String> {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!("invalid size {raw:?}: expected WIDTHxHEIGHT"));
        }
        let value: u32 = part
            .parse()
            .map_err(|_| format!("invalid size {raw:?}: expected WIDTHxHEIGHT"))?;
        if value == 0 {
            return Err(format!("invalid size {raw:?}: dimensions must be positive"));
        }
        Ok(value)
    };
    let width = parse_part(width_raw)?;
    let height = parse_part(height_raw)?;
    Ok((width, height))
}

/// `--new-display[=WIDTHxHEIGHT[/DPI]]` specification.
///
/// Missing width/height means use the main display size; missing DPI means use
/// the main display density.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewDisplay {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub dpi: Option<u32>,
}

impl NewDisplay {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case("default") {
            return Ok(Self::default());
        }
        let (size_raw, dpi_raw) = match raw.split_once('/') {
            Some((size, dpi)) => (size, Some(dpi)),
            None => (raw, None),
        };
        let (width, height) = if size_raw.is_empty() {
            (None, None)
        } else {
            let (width, height) = parse_video_size(size_raw)?;
            (Some(width), Some(height))
        };
        let dpi = match dpi_raw {
            Some(raw) => {
                if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(format!(
                        "invalid dpi {raw:?} in --new-display={raw}: expected a positive integer"
                    ));
                }
                let value: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid dpi {raw:?}: expected a positive integer"))?;
                if value == 0 {
                    return Err(format!("invalid dpi {raw:?}: must be positive"));
                }
                Some(value)
            }
            None => None,
        };
        if width.is_none() && dpi.is_none() {
            return Err(format!(
                "invalid --new-display value {raw:?}: expected WIDTHxHEIGHT[/DPI]"
            ));
        }
        Ok(Self { width, height, dpi })
    }

    pub fn encode(&self) -> String {
        if let (Some(width), Some(height)) = (self.width, self.height) {
            match self.dpi {
                Some(dpi) => format!("{width}x{height}/{dpi}"),
                None => format!("{width}x{height}"),
            }
        } else if let Some(dpi) = self.dpi {
            format!("/{dpi}")
        } else {
            "default".to_owned()
        }
    }

    pub fn size(&self) -> Option<(u32, u32)> {
        self.width.zip(self.height)
    }
}

/// Video capture options forwarded from `box-mirror` to the on-device agent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MirrorVideoConfig {
    pub display_id: Option<i32>,
    pub new_display: Option<NewDisplay>,
    pub video_source: VideoSource,
    pub camera_facing: Option<CameraFacing>,
    pub camera_size: Option<(u32, u32)>,
}

impl MirrorVideoConfig {
    /// Compact key=value representation passed as an extra agent launch argument.
    pub fn encode(&self) -> String {
        let mut parts = Vec::new();
        if let Some(display_id) = self.display_id {
            parts.push(format!("display_id={display_id}"));
        }
        if let Some(new_display) = self.new_display {
            parts.push(format!("new_display={}", new_display.encode()));
        }
        if self.video_source != VideoSource::Display {
            parts.push(format!("video_source={}", self.video_source.as_str()));
        }
        if let Some(facing) = self.camera_facing {
            parts.push(format!("camera_facing={}", facing.as_str()));
        }
        if let Some((width, height)) = self.camera_size {
            parts.push(format!("camera_size={width}x{height}"));
        }
        parts.join(";")
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut config = Self::default();
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(config);
        }
        for part in raw.split(';') {
            if part.is_empty() {
                continue;
            }
            let (key, value) = part
                .split_once('=')
                .ok_or_else(|| format!("invalid mirror video option {part:?}"))?;
            match key {
                "display_id" => {
                    if value.is_empty()
                        || value.starts_with('-')
                        || !value.bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(format!("invalid display id {value:?}: must be >= 0"));
                    }
                    let id: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid display id {value:?}: must be >= 0"))?;
                    config.display_id = Some(id);
                }
                "new_display" => config.new_display = Some(NewDisplay::parse(value)?),
                "video_source" => config.video_source = VideoSource::parse(value)?,
                "camera_facing" => config.camera_facing = Some(CameraFacing::parse(value)?),
                "camera_size" => config.camera_size = Some(parse_video_size(value)?),
                other => return Err(format!("unknown mirror video option {other:?}")),
            }
        }
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.display_id.is_some() && self.new_display.is_some() {
            return Err("--new-display cannot be used with --display-id".to_owned());
        }
        if self.video_source != VideoSource::Camera
            && (self.camera_facing.is_some() || self.camera_size.is_some())
        {
            return Err(
                "--camera-facing and --camera-size require --video-source=camera".to_owned(),
            );
        }
        Ok(())
    }
}
