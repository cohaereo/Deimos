use deimos_data::tfx::geometry::AxisAlignedBBox;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

use crate::{renderer::cascades::CascadeCalculator, visibility::frustum::Frustum};

// A simple camera controller (X forward, Z up)
pub struct Camera {
    pub position: Vec3,
    pub rotation: Quat,

    pub projection: CameraProjection,
    pub near: f32,
    pub far: f32,

    pub fov_y: f32,
    pub max_ortho_width: f32,

    pub aspect_ratio: f32,
    pub culling_frustum: Frustum,
    pub world_to_camera: Mat4,
    pub camera_to_projective: Mat4,
    pub world_to_projective: Mat4,

    pub world_to_projective_finite: Mat4,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            // projection: CameraProjection::perspective(90.0, Self::NEAR, Self::FAR),
            projection: CameraProjection::Perspective,
            near: Self::NEAR,
            far: 50000.0,
            fov_y: 90.0,
            max_ortho_width: 2.0,
            aspect_ratio: 16. / 9.,
            culling_frustum: Frustum::default(),
            world_to_camera: Mat4::IDENTITY,
            camera_to_projective: Mat4::IDENTITY,
            world_to_projective: Mat4::IDENTITY,
            world_to_projective_finite: Mat4::IDENTITY,
        }
    }
}

impl Camera {
    pub const NEAR: f32 = 0.01;

    pub fn update(&mut self) {
        self.fov_y += 10.0;
        self.culling_frustum = Frustum::from_camera(self);
        self.fov_y -= 10.0;

        self.world_to_camera = self.view_matrix();
        self.camera_to_projective = self.projection_matrix(self.aspect_ratio);
        self.world_to_projective = self.camera_to_projective * self.world_to_camera;
        self.world_to_projective_finite = self.projection_matrix_standard() * self.world_to_camera;
    }

    pub fn view_matrix(&self) -> glam::Mat4 {
        glam::Mat4::look_at_rh(
            self.position,
            self.position + self.rotation.mul_vec3(Vec3::X),
            Vec3::Z,
        )
    }

    pub fn projection_matrix(&self, aspect_ratio: f32) -> glam::Mat4 {
        self.projection.matrix(
            aspect_ratio,
            match self.projection {
                CameraProjection::Perspective => self.fov_y,
                CameraProjection::Orthographic => self.max_ortho_width,
            },
            self.near,
            self.far,
        )
    }

    pub fn projection_matrix_standard(&self) -> glam::Mat4 {
        self.projection.matrix_standard(
            self.aspect_ratio,
            match self.projection {
                CameraProjection::Perspective => self.fov_y,
                CameraProjection::Orthographic => self.max_ortho_width,
            },
            self.near,
            self.far,
        )
    }

    pub fn projection_matrix_slice(&self, near: f32, far: f32) -> glam::Mat4 {
        let f = 1.0 / f32::tan(0.5 * self.fov_y.to_radians());
        let far = (1. / far) * near;
        Mat4::from_cols(
            Vec4::new(f / self.aspect_ratio, 0.0, 0.0, 0.0),
            Vec4::new(0.0, f, 0.0, 0.0),
            Vec4::new(0.0, 0.0, far, -1.0),
            Vec4::new(0.0, 0.0, near, 0.0),
        )
    }

    pub fn forward(&self) -> Vec3 {
        self.rotation.mul_vec3(Vec3::X)
    }

    pub fn right(&self) -> Vec3 {
        self.rotation.mul_vec3(-Vec3::Y)
    }

    pub fn up(&self) -> Vec3 {
        self.rotation.mul_vec3(Vec3::Z)
    }

    pub fn is_visible(&self, aabb: &AxisAlignedBBox) -> bool {
        if !self.culling_frustum.aabb_intersecting(aabb) {
            return false;
        }

        // Project the AABB corners to check how big they appear on screen
        let corners = aabb.points();
        let mut min_ndc = Vec3::splat(f32::MAX);
        let mut max_ndc = Vec3::splat(f32::MIN);
        for corner in &corners {
            let world_pos = corner.extend(1.0);
            let clip_pos = self.world_to_projective_finite * world_pos;
            let ndc_pos = clip_pos.truncate() / clip_pos.w;

            min_ndc = min_ndc.min(ndc_pos);
            max_ndc = max_ndc.max(ndc_pos);
        }

        // If the projected size is too small, consider it not visible
        let ndc_size = max_ndc - min_ndc;
        let screen_size_threshold = 0.01; // Adjust this threshold as needed
        !(ndc_size.x < screen_size_threshold && ndc_size.y < screen_size_threshold)
    }

    /// Returns (`world_to_camera`, `camera_to_projective`) matrices for cascaded shadow mapping.
    pub fn build_shadow_cascade(&self, light_dir: Vec3, z_start: f32, z_end: f32) -> (Mat4, Mat4) {
        let z_start = self.near.max(z_start);
        let z_end = z_end.max(z_start + 0.01);

        let projection = self.projection_matrix_slice(z_start, z_end);
        let frustum = Frustum::from_view_and_projection(self.world_to_camera, projection);
        let corners = frustum.points;
        let center = frustum.center();

        let light_dir = if light_dir.length_squared() > 1e-8 {
            light_dir.normalize()
        } else {
            -Vec3::Z
        };

        let radius = corners
            .iter()
            .map(|corner| Vec3::from(*corner).distance(center))
            .fold(0.0f32, f32::max)
            .max(0.01);

        let eye = center - light_dir * radius;

        let world_to_camera = Mat4::look_at_rh(eye, center, Vec3::Z);

        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        let mut min_z = f32::MAX;
        let mut max_z = f32::MIN;

        for corner in &corners {
            let transformed = world_to_camera.transform_point3(Vec3::from(*corner));
            min_x = min_x.min(transformed.x);
            max_x = max_x.max(transformed.x);
            min_y = min_y.min(transformed.y);
            max_y = max_y.max(transformed.y);
            min_z = min_z.min(transformed.z);
            max_z = max_z.max(transformed.z);
        }

        let half_extent = ((max_x - min_x).max(max_y - min_y) * 0.5).max(0.01);
        let texel_size = half_extent * 2.0 / CascadeCalculator::SHADOW_MAP_RESOLUTION.0 as f32;
        let center_x = ((min_x + max_x) * 0.5 / texel_size).round() * texel_size;
        let center_y = ((min_y + max_y) * 0.5 / texel_size).round() * texel_size;
        let padded_half_extent = half_extent + texel_size;

        const SHADOW_CASTER_PADDING: f32 = 500.0;

        let near = -max_z - SHADOW_CASTER_PADDING;
        let far = (-min_z + SHADOW_CASTER_PADDING).max(near + 0.01);

        let camera_to_projective = Mat4::orthographic_rh(
            center_x - padded_half_extent,
            center_x + padded_half_extent,
            center_y - padded_half_extent,
            center_y + padded_half_extent,
            near,
            far,
        );

        (world_to_camera, camera_to_projective)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum CameraProjection {
    Perspective,
    Orthographic,
}

impl CameraProjection {
    /// Generates a projection matrix compatible with Tiger's projection matrices
    pub fn matrix(
        &self,
        aspect: f32,
        fov_or_max_width: f32,
        near: f32,
        ortho_far: f32,
    ) -> glam::Mat4 {
        match self {
            Self::Perspective => {
                Mat4::perspective_infinite_reverse_rh(fov_or_max_width.to_radians(), aspect, near)
            }
            Self::Orthographic => {
                let extents = Vec2::new(fov_or_max_width, fov_or_max_width / aspect) * 0.5;
                glam::Mat4::orthographic_rh(
                    -extents.x, extents.x, -extents.y, extents.y, ortho_far, near,
                )
            }
        }
    }

    /// Generates a projection matrix compatible with Tiger's projection matrices
    pub fn matrix_finite(
        &self,
        aspect: f32,
        fov_or_max_width: f32,
        near: f32,
        far: f32,
    ) -> glam::Mat4 {
        match self {
            Self::Perspective => {
                let f = 1.0 / f32::tan(0.5 * fov_or_max_width.to_radians());
                let far = (1. / far) * near;
                Mat4::from_cols(
                    Vec4::new(f / aspect, 0.0, 0.0, 0.0),
                    Vec4::new(0.0, f, 0.0, 0.0),
                    Vec4::new(0.0, 0.0, far, -1.0),
                    Vec4::new(0.0, 0.0, near, 0.0),
                )
            }
            Self::Orthographic => {
                let extents = Vec2::new(fov_or_max_width, fov_or_max_width / aspect) * 0.5;
                glam::Mat4::orthographic_rh(-extents.x, extents.x, -extents.y, extents.y, far, near)
            }
        }
    }

    /// Standard matrix as used by glam and other common graphics libraries
    pub fn matrix_standard(
        &self,
        aspect: f32,
        fov_or_max_width: f32,
        near: f32,
        far: f32,
    ) -> glam::Mat4 {
        match self {
            Self::Perspective => {
                Mat4::perspective_rh(fov_or_max_width.to_radians(), aspect, near, far)
            }
            Self::Orthographic => self.matrix(aspect, fov_or_max_width, near, far),
        }
    }
}
