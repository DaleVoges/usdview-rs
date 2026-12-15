//! Free orbit camera: tumble around a target, pan, dolly, frame bounds.

use usd_core::{Bounds, CameraView};

#[derive(Debug, Clone, PartialEq)]
pub struct OrbitCamera {
    pub target: [f64; 3],
    pub distance: f64,
    /// Degrees around the up axis.
    pub yaw: f64,
    /// Degrees above the ground plane.
    pub pitch: f64,
    pub fov_y_degrees: f64,
    pub z_up: bool,
    /// Viewport width / height, for framing.
    pub aspect: f64,
    /// Size of what was last framed, for clipping planes.
    scene_radius: f64,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: [0.0; 3],
            distance: 10.0,
            yaw: 35.0,
            pitch: 20.0,
            fov_y_degrees: 50.0,
            z_up: false,
            aspect: 1.5,
            scene_radius: 5.0,
        }
    }
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn normalize(a: [f64; 3]) -> [f64; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-12);
    scale(a, 1.0 / l)
}

impl OrbitCamera {
    pub fn up(&self) -> [f64; 3] {
        if self.z_up { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] }
    }

    /// Unit vector from the target towards the eye.
    fn back(&self) -> [f64; 3] {
        let (yaw, pitch) = (self.yaw.to_radians(), self.pitch.to_radians());
        let horizontal = pitch.cos();
        if self.z_up {
            [horizontal * yaw.sin(), -horizontal * yaw.cos(), pitch.sin()]
        } else {
            [horizontal * yaw.sin(), pitch.sin(), horizontal * yaw.cos()]
        }
    }

    pub fn eye(&self) -> [f64; 3] {
        add(self.target, scale(self.back(), self.distance))
    }

    pub fn view(&self) -> CameraView {
        let radius = self.scene_radius.max(1e-4);
        let near = (self.distance - radius * 2.0).max(self.distance * 0.001).max(1e-4);
        let far = self.distance + radius * 4.0 + 1.0;
        CameraView::Free {
            eye: self.eye(),
            target: self.target,
            up: self.up(),
            fov_y_degrees: self.fov_y_degrees,
            near,
            far,
        }
    }

    /// Drag in pixels; a full viewport-width drag turns about 180 degrees.
    pub fn tumble(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx as f64 * 0.4;
        self.pitch = (self.pitch + dy as f64 * 0.4).clamp(-89.0, 89.0);
    }

    /// Moves the target with the cursor; `viewport_height` in the same pixels as dx/dy.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_height: f32) {
        let back = self.back();
        let right = normalize(cross(self.up(), back));
        let up = cross(back, right);
        let world_per_pixel =
            2.0 * self.distance * (self.fov_y_degrees.to_radians() * 0.5).tan() / viewport_height.max(1.0) as f64;
        let delta = add(scale(right, -dx as f64 * world_per_pixel), scale(up, dy as f64 * world_per_pixel));
        self.target = add(self.target, delta);
    }

    /// factor > 1 moves away, < 1 moves closer.
    pub fn dolly(&mut self, factor: f64) {
        self.distance = (self.distance * factor).max(self.scene_radius * 1e-4).max(1e-5);
    }

    pub fn frame(&mut self, bounds: &Bounds) {
        let radius = bounds.radius().max(1e-3);
        self.target = bounds.center();
        self.scene_radius = radius;
        // Fit in whichever field of view is narrower.
        let half_v = self.fov_y_degrees.to_radians() * 0.5;
        let half_h = (half_v.tan() * self.aspect).atan();
        self.distance = radius / half_v.min(half_h).sin() * 1.05;
    }

    /// Keeps the clipping planes sensible for the whole stage.
    pub fn set_scene_radius(&mut self, radius: f64) {
        self.scene_radius = radius.max(1e-3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_centers_target() {
        let mut cam = OrbitCamera::default();
        cam.frame(&Bounds { min: [-1.0, 0.0, -1.0], max: [1.0, 2.0, 1.0] });
        assert_eq!(cam.target, [0.0, 1.0, 0.0]);
        let eye = cam.eye();
        let d: f64 = (0..3).map(|i| (eye[i] - cam.target[i]).powi(2)).sum::<f64>().sqrt();
        assert!((d - cam.distance).abs() < 1e-9);
    }

    #[test]
    fn z_up_eye_is_above_target_when_pitched() {
        let cam = OrbitCamera { z_up: true, pitch: 45.0, ..Default::default() };
        assert!(cam.eye()[2] > cam.target[2]);
    }
}
