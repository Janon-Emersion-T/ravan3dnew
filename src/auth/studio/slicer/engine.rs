use super::*;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    time::{Instant, sleep},
};

const OUTPUT_LIMIT: u64 = 32 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(45);
const ESTIMATE_FAILED: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "The slicer could not estimate this model",
);

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    pub bed_width_mm: i32,
    pub bed_depth_mm: i32,
    pub bed_height_mm: i32,
    pub nozzle_microns: i32,
    pub layer_microns: i32,
    pub filament_microns: i32,
    pub density_mg_per_cm3: i32,
    pub infill_percent: i32,
    pub perimeters: i32,
}

impl Profile {
    pub(super) fn validate(&self) -> Result<()> {
        let fits = [
            (self.bed_width_mm, 50, 1000),
            (self.bed_depth_mm, 50, 1000),
            (self.bed_height_mm, 50, 1000),
            (self.nozzle_microns, 200, 1000),
            (self.layer_microns, 50, 500),
            (self.filament_microns, 1700, 3000),
            (self.density_mg_per_cm3, 500, 4000),
            (self.infill_percent, 0, 100),
            (self.perimeters, 1, 8),
        ];
        if fits
            .into_iter()
            .any(|(value, min, max)| !(min..=max).contains(&value))
            || self.layer_microns * 4 > self.nozzle_microns * 3
        {
            return Err(bad());
        }
        Ok(())
    }

    fn config(&self) -> String {
        let units_mm = |number| f64::from(number) / 1000.0;
        format!(
            "printer_technology = FFF\nbed_shape = 0x0,{w}x0,{w}x{d},0x{d}\nmax_print_height = {h}\n\
             nozzle_diameter = {nozzle}\nlayer_height = {layer}\nfirst_layer_height = {layer}\n\
             filament_diameter = {filament}\nfilament_density = {density}\nfill_density = {infill}%\n\
             perimeters = {perimeters}\nbinary_gcode = 0\npost_process =\n",
            w = self.bed_width_mm,
            d = self.bed_depth_mm,
            h = self.bed_height_mm,
            nozzle = units_mm(self.nozzle_microns),
            layer = units_mm(self.layer_microns),
            filament = units_mm(self.filament_microns),
            density = units_mm(self.density_mg_per_cm3),
            infill = self.infill_percent,
            perimeters = self.perimeters,
        )
    }
}

pub(super) fn executable() -> Result<PathBuf> {
    let path = std::env::var_os("STUDIO_PRUSA_SLICER_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(UNAVAILABLE)?;
    let binary = path.canonicalize().map_err(|_| UNAVAILABLE)?;
    if !binary.is_file() {
        return Err(UNAVAILABLE);
    }
    Ok(binary)
}

struct Workspace(PathBuf);

impl Workspace {
    fn create() -> Result<Self> {
        let directory = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| UNAVAILABLE)?
            .join(format!("ravan-slice-{}", Uuid::new_v4()));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        builder.create(&directory).map_err(|_| UNAVAILABLE)?;
        Ok(Self(directory))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Estimate {
    pub seconds: i32,
    pub material_mg: i32,
}

fn read_time(value: &str) -> Option<i32> {
    let mut total = 0_i32;
    let mut last_factor = i32::MAX;
    for part in value.split_ascii_whitespace() {
        let (amount, unit) = part.split_at_checked(part.len().checked_sub(1)?)?;
        let factor = match unit {
            "d" => 86_400,
            "h" => 3600,
            "m" => 60,
            "s" => 1,
            _ => return None,
        };
        let amount = amount.parse::<i32>().ok().filter(|n| *n >= 0)?;
        if factor >= last_factor {
            return None;
        }
        last_factor = factor;
        total = total.checked_add(amount.checked_mul(factor)?)?;
    }
    (1..=30 * 86_400).contains(&total).then_some(total)
}

fn read_mass(value: &str) -> Option<i32> {
    let (whole, decimal) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(decimal.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let whole: i32 = whole.parse().ok()?;
    let mut milligrams = decimal
        .bytes()
        .take(3)
        .fold(0_i32, |n, c| n * 10 + i32::from(c - b'0'));
    milligrams *= 10_i32.pow(3 - decimal.len().min(3) as u32);
    if decimal
        .as_bytes()
        .get(3)
        .is_some_and(|digit| *digit >= b'5')
    {
        milligrams += 1;
    }
    let mass = whole.checked_mul(1000)?.checked_add(milligrams)?;
    (1..=100_000_000).contains(&mass).then_some(mass)
}

fn summary(text: &str) -> Result<Estimate> {
    let mut seconds = None;
    let mut material_mg = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("; estimated printing time (normal mode) = ")
            && seconds
                .replace(read_time(value.trim()).ok_or(ESTIMATE_FAILED)?)
                .is_some()
        {
            return Err(ESTIMATE_FAILED);
        }
        if let Some(value) = line.strip_prefix("; total filament used [g] = ")
            && material_mg
                .replace(read_mass(value.trim()).ok_or(ESTIMATE_FAILED)?)
                .is_some()
        {
            return Err(ESTIMATE_FAILED);
        }
    }
    Ok(Estimate {
        seconds: seconds.ok_or(ESTIMATE_FAILED)?,
        material_mg: material_mg.ok_or(ESTIMATE_FAILED)?,
    })
}

fn slicer_command(binary: &Path, dir: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C")
        .args([
            "--export-gcode",
            "--load",
            "profile.ini",
            "--datadir",
            ".",
            "--output",
            "estimate.gcode",
            "approved.stl",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
    }
    command
}

async fn run(binary: &Path, dir: &Path) -> Result<Estimate> {
    let output = dir.join("estimate.gcode");
    let mut child = slicer_command(binary, dir)
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(status) = child.try_wait().map_err(|_| ESTIMATE_FAILED)? {
            if !status.success() {
                return Err(ESTIMATE_FAILED);
            }
            break;
        }
        if Instant::now() >= deadline
            || tokio::fs::metadata(&output)
                .await
                .is_ok_and(|file| file.len() > OUTPUT_LIMIT)
        {
            let _ = child.kill().await;
            return Err(ESTIMATE_FAILED);
        }
        sleep(Duration::from_millis(100)).await;
    }
    let file = tokio::fs::File::open(output)
        .await
        .map_err(|_| ESTIMATE_FAILED)?;
    let mut buffer = Vec::new();
    file.take(OUTPUT_LIMIT + 1)
        .read_to_end(&mut buffer)
        .await
        .map_err(|_| ESTIMATE_FAILED)?;
    if buffer.len() as u64 > OUTPUT_LIMIT {
        return Err(ESTIMATE_FAILED);
    }
    summary(std::str::from_utf8(&buffer).map_err(|_| ESTIMATE_FAILED)?)
}

pub(super) async fn estimate(binary: &Path, model: Vec<u8>, profile: Profile) -> Result<Estimate> {
    profile.validate()?;
    let dimensions = [
        profile.bed_width_mm,
        profile.bed_depth_mm,
        profile.bed_height_mm,
    ];
    let stl = tokio::task::spawn_blocking(move || {
        let (rotated, mesh) = geometry::rotate_glb(&model, geometry::Axis::X, 1, "mm")?;
        if mesh.solid_volume.is_none()
            || mesh
                .dimensions
                .into_iter()
                .zip(dimensions)
                .any(|(axis, bound)| axis > f64::from(bound))
        {
            return Err(ESTIMATE_FAILED);
        }
        geometry::binary_stl_in_mm(&rotated)
    })
    .await
    .map_err(|_| ESTIMATE_FAILED)??;
    let workspace = Workspace::create()?;
    tokio::fs::write(workspace.0.join("approved.stl"), stl)
        .await
        .map_err(|_| UNAVAILABLE)?;
    tokio::fs::write(workspace.0.join("profile.ini"), profile.config())
        .await
        .map_err(|_| UNAVAILABLE)?;
    run(binary, &workspace.0).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_documented_summary_and_rejects_incomplete_or_ambiguous_estimates() {
        let good = "G28\n; estimated printing time (normal mode) = 1h 20m 12s\n; total filament used [g] = 12.3456\n";
        assert_eq!(
            summary(good).unwrap(),
            Estimate {
                seconds: 4812,
                material_mg: 12_346
            }
        );
        assert!(summary(&format!("{good}{good}")).is_err());
        assert!(summary("; estimated printing time (normal mode) = 2m").is_err());
        assert!(summary(&good.replace("12.3456", "-12.34")).is_err());
        assert!(summary(&good.replace("1h 20m 12s", "2m 2m")).is_err());
    }

    #[test]
    fn command_uses_only_fixed_flags_and_generated_filenames() {
        let command = slicer_command(Path::new("trusted"), Path::new("private"));
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--export-gcode",
                "--load",
                "profile.ini",
                "--datadir",
                ".",
                "--output",
                "estimate.gcode",
                "approved.stl"
            ]
        );
    }
}
