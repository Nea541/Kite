use serde::{Deserialize, Serialize};

use super::asset::CaptureSourceKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl CaptureRect {
    pub fn right(self) -> i32 {
        self.x
            .saturating_add(self.width.min(i32::MAX as u32) as i32)
    }

    pub fn bottom(self) -> i32 {
        self.y
            .saturating_add(self.height.min(i32::MAX as u32) as i32)
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > left && bottom > top).then_some(Self {
            x: left,
            y: top,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
    }

    pub fn area(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum CapturePermission {
    Granted,
    Denied,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSourceDescriptor {
    pub id: String,
    pub kind: CaptureSourceKind,
    pub name: String,
    #[serde(default)]
    pub display_bounds: Option<CaptureRect>,
    pub scale_factor: f64,
    #[serde(default)]
    pub thumbnail_path: Option<String>,
    pub permission: CapturePermission,
    #[serde(default)]
    pub process_id: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::CaptureRect;

    #[test]
    fn rectangles_handle_negative_coordinates_and_intersections() {
        let left = CaptureRect {
            x: -1920,
            y: -200,
            width: 1920,
            height: 1080,
        };
        let right = CaptureRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert!(left.contains(-1, 0));
        assert_eq!(right.intersection(left), None);
        let overlap = CaptureRect {
            x: -10,
            y: 10,
            width: 30,
            height: 30,
        };
        assert_eq!(
            right.intersection(overlap),
            Some(CaptureRect {
                x: 0,
                y: 10,
                width: 20,
                height: 30,
            })
        );
    }
}
