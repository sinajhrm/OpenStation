//! Orbit camera for a Z-up station: orbit / pan / zoom about a target point,
//! fit-to-bounds, view-cube presets, scene-aware near/far planes, and the
//! matrices and picking rays derived from them.
//!
//! All math is `f64` so picking and snapping results are exact enough to
//! assert in tests; renderers convert to `f32` at the GPU boundary.
//! Projection targets wgpu/D3D/Metal/Vulkan clip space (depth 0..1).

use glam::{DMat4, DVec2, DVec3, DVec4};
use station_model::mesh::Aabb;

/// Steepest elevation the camera may reach (exactly straight up/down is
/// allowed: the up vector is derived from yaw/pitch, never from world Z, so
/// there is no look-at singularity).
const MAX_PITCH: f64 = std::f64::consts::FRAC_PI_2;
/// Closest the camera may get to its target, in millimetres.
const MIN_DISTANCE: f64 = 1.0;
/// Farthest the camera may get, in millimetres (100 km).
const MAX_DISTANCE: f64 = 1.0e8;

/// The view-cube presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPreset {
    /// Looking from +X toward −X (screen right = +Y).
    Front,
    /// Looking from −X toward +X.
    Back,
    /// Looking from +Y toward −Y (screen right = −X).
    Right,
    /// Looking from −Y toward +Y.
    Left,
    /// Looking straight down from +Z (screen up = −X, screen right = +Y).
    Top,
    /// Looking straight up from −Z.
    Bottom,
    /// From the +X+Y+Z octant, 35.26° above the horizon (true isometric).
    Iso,
}

/// A ray in world space. `dir` is unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Ray origin.
    pub origin: DVec3,
    /// Unit direction.
    pub dir: DVec3,
}

impl Ray {
    /// The point at parameter `t`.
    #[must_use]
    pub fn at(self, t: f64) -> DVec3 {
        self.origin + self.dir * t
    }
}

/// An orbit camera. Angles in radians; distances in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// The point the camera orbits and looks at.
    pub target: DVec3,
    /// Distance from target to eye.
    distance: f64,
    /// Azimuth about world +Z, from +X toward +Y.
    yaw: f64,
    /// Elevation above the XY plane, in `-π/2..=π/2`.
    pitch: f64,
    /// Vertical field of view.
    pub fov_y: f64,
    /// Radius of the scene around `target` used for near/far planes.
    scene_radius: f64,
    /// Parallel projection (no perspective): the view at the target's
    /// depth keeps the size the perspective view has there, so switching
    /// keeps what is in view; distance still zooms.
    pub orthographic: bool,
}

impl Default for Camera {
    fn default() -> Self {
        let mut cam = Self {
            target: DVec3::ZERO,
            distance: 3000.0,
            yaw: 0.0,
            pitch: 0.0,
            fov_y: 45f64.to_radians(),
            scene_radius: 2000.0,
            orthographic: false,
        };
        cam.set_preset(ViewPreset::Iso);
        cam
    }
}

impl Camera {
    /// Distance from target to eye.
    #[must_use]
    pub fn distance(&self) -> f64 {
        self.distance
    }

    /// Azimuth (radians).
    #[must_use]
    pub fn yaw(&self) -> f64 {
        self.yaw
    }

    /// Elevation (radians).
    #[must_use]
    pub fn pitch(&self) -> f64 {
        self.pitch
    }

    /// Unit vector from target toward the eye.
    #[must_use]
    pub fn back(&self) -> DVec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        DVec3::new(cp * cy, cp * sy, sp)
    }

    /// Eye position.
    #[must_use]
    pub fn eye(&self) -> DVec3 {
        self.target + self.back() * self.distance
    }

    /// Screen-up direction in world space: the derivative of [`Self::back`]
    /// with respect to pitch — always orthogonal to the view direction, even
    /// looking straight down.
    #[must_use]
    pub fn up(&self) -> DVec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        DVec3::new(-sp * cy, -sp * sy, cp)
    }

    /// Screen-right direction in world space.
    #[must_use]
    pub fn right(&self) -> DVec3 {
        (-self.back()).cross(self.up())
    }

    /// Rotate about the target: `d_yaw` around world Z, `d_pitch` toward the
    /// pole (clamped at straight up/down).
    pub fn orbit(&mut self, d_yaw: f64, d_pitch: f64) {
        if d_yaw.is_finite() {
            self.yaw = (self.yaw + d_yaw).rem_euclid(std::f64::consts::TAU);
        }
        if d_pitch.is_finite() {
            self.pitch = (self.pitch + d_pitch).clamp(-MAX_PITCH, MAX_PITCH);
        }
    }

    /// Rotate about `pivot` (a point under the pointer, say) instead of the
    /// target: the camera turns as a rigid body around it, so the pivot
    /// stays where it is on the screen.
    pub fn orbit_about(&mut self, pivot: DVec3, d_yaw: f64, d_pitch: f64) {
        if !pivot.is_finite() {
            self.orbit(d_yaw, d_pitch);
            return;
        }
        let off = self.target - pivot;
        let (x, y, z) = (
            off.dot(self.right()),
            off.dot(self.up()),
            off.dot(self.back()),
        );
        self.orbit(d_yaw, d_pitch);
        let moved = pivot + self.right() * x + self.up() * y + self.back() * z;
        if moved.is_finite() {
            self.target = moved;
        }
    }

    /// Slide target and eye together in the screen plane. `delta` is in
    /// fractions of the viewport height (so panning feels the same at any
    /// zoom): +x moves the scene right, +y moves it up.
    pub fn pan(&mut self, delta: DVec2) {
        if !delta.is_finite() {
            return;
        }
        let height_at_target = 2.0 * self.distance * (self.fov_y * 0.5).tan();
        self.target -= (self.right() * delta.x + self.up() * delta.y) * height_at_target;
    }

    /// Multiply the distance by `factor` (< 1 zooms in), clamped.
    pub fn zoom(&mut self, factor: f64) {
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
        }
    }

    /// Zoom by `factor` toward the point under a viewport pixel: the point
    /// of the target's depth plane under the cursor stays under it (CAD
    /// style "zoom to cursor"). Falls back to [`Camera::zoom`] when the
    /// pixel has no ray.
    pub fn zoom_at(&mut self, factor: f64, pixel: DVec2, size: DVec2) {
        let before = self.focal_point(pixel, size);
        self.zoom(factor);
        if let (Some(a), Some(b)) = (before, self.focal_point(pixel, size)) {
            let shift = a - b;
            if shift.is_finite() {
                self.target += shift;
            }
        }
    }

    /// Where the ray through a pixel meets the plane through the target
    /// facing the camera.
    fn focal_point(&self, pixel: DVec2, size: DVec2) -> Option<DVec3> {
        let ray = self.ray_through(pixel, size)?;
        let n = self.back();
        let denom = ray.dir.dot(n);
        if denom.abs() < 1e-12 {
            return None;
        }
        let t = (self.target - ray.origin).dot(n) / denom;
        t.is_finite().then(|| ray.at(t))
    }

    /// Set the scene radius that near/far planes must cover.
    pub fn set_scene_radius(&mut self, radius: f64) {
        if radius.is_finite() && radius > 0.0 {
            self.scene_radius = radius;
        }
    }

    /// Frame a bounding box: look at its centre from the current direction,
    /// at the distance where its bounding sphere fits the narrower field of
    /// view of a viewport with this `aspect` (width / height).
    pub fn fit(&mut self, bounds: Aabb, aspect: f64) {
        let center = bounds.center().as_dvec3();
        let radius = f64::from(bounds.bounding_radius()).max(MIN_DISTANCE);
        let half_v = self.fov_y * 0.5;
        let half_h = (half_v.tan() * aspect.max(1e-3)).atan();
        let half = half_v.min(half_h);
        self.target = center;
        self.distance = (radius / half.sin()).clamp(MIN_DISTANCE, MAX_DISTANCE);
        self.scene_radius = radius;
    }

    /// Jump to a view-cube preset (keeps target and distance).
    pub fn set_preset(&mut self, preset: ViewPreset) {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
        let (yaw, pitch) = match preset {
            ViewPreset::Front => (0.0, 0.0),
            ViewPreset::Back => (PI, 0.0),
            ViewPreset::Right => (FRAC_PI_2, 0.0),
            ViewPreset::Left => (3.0 * FRAC_PI_2, 0.0),
            ViewPreset::Top => (0.0, FRAC_PI_2),
            ViewPreset::Bottom => (0.0, -FRAC_PI_2),
            // atan(1/√2) = 35.264°: the elevation of the (1,1,1) diagonal.
            ViewPreset::Iso => (FRAC_PI_4, (1.0 / 2f64.sqrt()).atan()),
        };
        self.yaw = yaw;
        self.pitch = pitch;
    }

    /// Near and far clip distances covering the scene sphere around the
    /// target, with a near plane never closer than 1/10 000 of the far one
    /// (depth-precision sanity).
    #[must_use]
    pub fn clip_planes(&self) -> (f64, f64) {
        let far = self.distance + self.scene_radius * 1.5;
        if self.orthographic {
            // Parallel rays: the near plane may lie behind the eye, so a
            // scene the eye is inside is not cut.
            return (self.distance - self.scene_radius * 1.5, far);
        }
        let near = (self.distance - self.scene_radius * 1.5).max(far * 1e-4);
        (near, far)
    }

    /// Half the view's height at the target's depth (mm): what a parallel
    /// projection shows above and below the target.
    #[must_use]
    pub fn half_height(&self) -> f64 {
        self.distance * (self.fov_y * 0.5).tan()
    }

    /// World → view matrix (right-handed; the camera looks down its −Z).
    #[must_use]
    pub fn view(&self) -> DMat4 {
        // Built from the orthonormal camera basis directly: no look-at
        // degeneracy at the poles.
        let (s, u, b) = (self.right(), self.up(), self.back());
        let eye = self.eye();
        DMat4::from_cols(
            DVec4::new(s.x, u.x, b.x, 0.0),
            DVec4::new(s.y, u.y, b.y, 0.0),
            DVec4::new(s.z, u.z, b.z, 0.0),
            DVec4::new(-eye.dot(s), -eye.dot(u), -eye.dot(b), 1.0),
        )
    }

    /// View → clip matrix for a viewport aspect (width / height): right-handed
    /// perspective with clip depth 0 at the near plane and 1 at the far plane.
    #[must_use]
    pub fn projection(&self, aspect: f64) -> DMat4 {
        let (near, far) = self.clip_planes();
        if self.orthographic {
            // Right-handed parallel projection, depth 0 at near, 1 at far
            // (the same depth convention as the perspective one).
            let half_h = self.half_height().max(1e-6);
            let half_w = half_h * aspect.max(1e-6);
            let a = 1.0 / (near - far);
            return DMat4::from_cols(
                DVec4::new(1.0 / half_w, 0.0, 0.0, 0.0),
                DVec4::new(0.0, 1.0 / half_h, 0.0, 0.0),
                DVec4::new(0.0, 0.0, a, 0.0),
                DVec4::new(0.0, 0.0, near * a, 1.0),
            );
        }
        let h = 1.0 / (self.fov_y * 0.5).tan();
        let w = h / aspect.max(1e-6);
        let r = far / (near - far);
        DMat4::from_cols(
            DVec4::new(w, 0.0, 0.0, 0.0),
            DVec4::new(0.0, h, 0.0, 0.0),
            DVec4::new(0.0, 0.0, r, -1.0),
            DVec4::new(0.0, 0.0, r * near, 0.0),
        )
    }

    /// World → clip.
    #[must_use]
    pub fn view_projection(&self, aspect: f64) -> DMat4 {
        self.projection(aspect) * self.view()
    }

    /// The picking ray through a viewport pixel. `pixel` is measured from the
    /// top-left corner; `size` is the viewport size in the same units.
    /// `None` for an empty viewport.
    #[must_use]
    pub fn ray_through(&self, pixel: DVec2, size: DVec2) -> Option<Ray> {
        if size.x <= 0.0 || size.y <= 0.0 || !pixel.is_finite() {
            return None;
        }
        let ndc = DVec2::new(2.0 * pixel.x / size.x - 1.0, 1.0 - 2.0 * pixel.y / size.y);
        let inv = self.view_projection(size.x / size.y).inverse();
        let near = inv.project_point3(DVec3::new(ndc.x, ndc.y, 0.0));
        let far = inv.project_point3(DVec3::new(ndc.x, ndc.y, 1.0));
        let dir = (far - near).normalize_or_zero();
        if dir == DVec3::ZERO {
            return None;
        }
        Some(Ray { origin: near, dir })
    }

    /// Where a world point lands in the viewport (top-left origin), or `None`
    /// if it is behind the camera.
    #[must_use]
    pub fn project(&self, point: DVec3, size: DVec2) -> Option<DVec2> {
        let clip = self.view_projection(size.x / size.y) * point.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(DVec2::new(
            (ndc.x + 1.0) * 0.5 * size.x,
            (1.0 - ndc.y) * 0.5 * size.y,
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::Vec3;

    #[test]
    fn orbiting_about_a_pivot_keeps_it_on_the_same_pixel() {
        let mut cam = Camera::default();
        let size = DVec2::new(800.0, 600.0);
        let pivot = cam.target + DVec3::new(300.0, -200.0, 100.0);
        let before = cam.project(pivot, size).unwrap();
        cam.orbit_about(pivot, 0.4, -0.2);
        let after = cam.project(pivot, size).unwrap();
        assert!((before - after).length() < 1e-6, "{before} {after}");
        // And the view did turn.
        assert!((cam.yaw() - Camera::default().yaw()).abs() > 0.3);
    }

    fn close(a: DVec3, b: DVec3, tol: f64) -> bool {
        (a - b).length() < tol
    }

    #[test]
    fn presets_put_the_eye_on_the_expected_axis() {
        let mut c = Camera::default();
        let cases = [
            (ViewPreset::Front, DVec3::X),
            (ViewPreset::Back, DVec3::NEG_X),
            (ViewPreset::Right, DVec3::Y),
            (ViewPreset::Left, DVec3::NEG_Y),
            (ViewPreset::Top, DVec3::Z),
            (ViewPreset::Bottom, DVec3::NEG_Z),
        ];
        for (preset, axis) in cases {
            c.set_preset(preset);
            assert!(close(c.back(), axis, 1e-12), "{preset:?}: {}", c.back());
        }
        c.set_preset(ViewPreset::Iso);
        assert!(close(c.back(), DVec3::ONE.normalize(), 1e-12));
    }

    #[test]
    fn zooming_at_the_cursor_keeps_the_point_under_it() {
        let mut c = Camera {
            target: DVec3::new(500.0, -200.0, 300.0),
            ..Camera::default()
        };
        let size = DVec2::new(1200.0, 800.0);
        let cursor = DVec2::new(900.0, 250.0);
        let under = c.focal_point(cursor, size).unwrap();
        c.zoom_at(0.5, cursor, size);
        assert!((c.distance() - 1500.0).abs() < 1e-9);
        let back = c.project(under, size).unwrap();
        assert!((back - cursor).length() < 1e-6, "{back}");
        // At the centre it is a plain zoom.
        let mut d = Camera::default();
        let t = d.target;
        d.zoom_at(0.5, size / 2.0, size);
        assert!(close(d.target, t, 1e-9));
    }

    #[test]
    fn basis_is_orthonormal_even_looking_straight_down() {
        let mut c = Camera::default();
        for preset in [ViewPreset::Top, ViewPreset::Bottom, ViewPreset::Iso] {
            c.set_preset(preset);
            let (b, u, r) = (c.back(), c.up(), c.right());
            for v in [b, u, r] {
                assert!((v.length() - 1.0).abs() < 1e-12);
            }
            assert!(b.dot(u).abs() < 1e-12 && b.dot(r).abs() < 1e-12 && u.dot(r).abs() < 1e-12);
        }
        // Front view: screen right is +Y, screen up is +Z.
        c.set_preset(ViewPreset::Front);
        assert!(close(c.right(), DVec3::Y, 1e-12));
        assert!(close(c.up(), DVec3::Z, 1e-12));
    }

    #[test]
    fn orbit_clamps_pitch_and_ignores_non_finite() {
        let mut c = Camera::default();
        c.orbit(0.0, 10.0);
        assert_eq!(c.pitch(), MAX_PITCH);
        c.orbit(f64::NAN, f64::INFINITY);
        assert_eq!(c.pitch(), MAX_PITCH);
    }

    #[test]
    fn zoom_and_pan_behave() {
        let mut c = Camera::default();
        c.set_preset(ViewPreset::Front);
        c.zoom(0.5);
        assert_eq!(c.distance(), 1500.0);
        c.zoom(0.0);
        assert_eq!(c.distance(), 1500.0);
        c.zoom(1e-12);
        assert_eq!(c.distance(), MIN_DISTANCE);
        c.zoom(1500.0);
        // Pan right by a full viewport height moves the target along −right.
        let before = c.target;
        c.pan(DVec2::new(1.0, 0.0));
        let h = 2.0 * c.distance() * (c.fov_y * 0.5).tan();
        assert!(close(c.target, before - DVec3::Y * h, 1e-9));
    }

    #[test]
    fn fit_frames_the_bounding_sphere() {
        let mut c = Camera::default();
        let b = Aabb {
            min: Vec3::new(1000.0, -100.0, 0.0),
            max: Vec3::new(1200.0, 100.0, 200.0),
        };
        c.fit(b, 16.0 / 9.0);
        assert!(close(c.target, DVec3::new(1100.0, 0.0, 100.0), 1e-9));
        let r = f64::from(b.bounding_radius());
        // Landscape: the vertical FOV is the narrower one.
        assert!((c.distance() - r / (c.fov_y * 0.5).sin()).abs() < 1e-9);
        let (near, far) = c.clip_planes();
        assert!(near < c.distance() - r && far > c.distance() + r);
    }

    #[test]
    fn clip_depth_is_zero_at_near_and_one_at_far() {
        let c = Camera::default();
        let (near, far) = c.clip_planes();
        let vp = c.view_projection(1.5);
        let fwd = -c.back();
        let depth = |d: f64| {
            let clip = vp * (c.eye() + fwd * d).extend(1.0);
            clip.z / clip.w
        };
        assert!(depth(near).abs() < 1e-9, "{}", depth(near));
        assert!((depth(far) - 1.0).abs() < 1e-9, "{}", depth(far));
        // The target sits strictly between.
        let mid = depth(c.distance());
        assert!(mid > 0.0 && mid < 1.0);
    }

    #[test]
    fn center_ray_points_at_the_target() {
        let c = Camera {
            target: DVec3::new(10.0, 20.0, 30.0),
            ..Camera::default()
        };
        let size = DVec2::new(800.0, 600.0);
        let ray = c.ray_through(size * 0.5, size).unwrap();
        let to_target = (c.target - ray.origin).normalize();
        assert!(
            close(ray.dir, to_target, 1e-9),
            "{} vs {to_target}",
            ray.dir
        );
        assert!(c.ray_through(DVec2::ZERO, DVec2::ZERO).is_none());
    }

    #[test]
    fn project_then_ray_hits_the_point() {
        let c = Camera::default();
        let size = DVec2::new(1024.0, 768.0);
        let p = DVec3::new(300.0, -200.0, 150.0);
        let px = c.project(p, size).unwrap();
        let ray = c.ray_through(px, size).unwrap();
        // Distance from p to the ray line.
        let v = p - ray.origin;
        let off = v - ray.dir * v.dot(ray.dir);
        assert!(off.length() < 1e-6, "{}", off.length());
        // A point behind the camera does not project.
        assert!(c.project(c.eye() + c.back() * 10.0, size).is_none());
    }

    #[test]
    fn orthographic_rays_are_parallel_and_sizes_do_not_shrink_with_depth() {
        let mut c = Camera {
            target: DVec3::new(100.0, 50.0, 0.0),
            ..Camera::default()
        };
        c.orthographic = true;
        let size = DVec2::new(1000.0, 800.0);
        // Every ray looks along the view direction.
        let a = c.ray_through(DVec2::new(10.0, 20.0), size).unwrap();
        let b = c.ray_through(DVec2::new(900.0, 700.0), size).unwrap();
        assert!(close(a.dir, -c.back(), 1e-9));
        assert!(close(b.dir, -c.back(), 1e-9));
        // Project, then the ray through that pixel passes the point.
        let p = DVec3::new(300.0, -200.0, 150.0);
        let px = c.project(p, size).unwrap();
        let ray = c.ray_through(px, size).unwrap();
        let v = p - ray.origin;
        assert!((v - ray.dir * v.dot(ray.dir)).length() < 1e-6);
        // A 100 mm segment across the view is as long on screen near the
        // eye as far behind the target.
        let r = c.right() * 100.0;
        let near = c.target + c.back() * 1000.0;
        let far = c.target - c.back() * 1000.0;
        let len = |cam: &Camera, o: DVec3| {
            cam.project(o + r, size)
                .unwrap()
                .distance(cam.project(o, size).unwrap())
        };
        assert!((len(&c, near) - len(&c, far)).abs() < 1e-9);
        // At the target's depth it is as long as with perspective.
        let ortho = len(&c, c.target);
        c.orthographic = false;
        let persp = len(&c, c.target);
        assert!((persp - ortho).abs() < 1e-6, "{persp} vs {ortho}");
    }
}
