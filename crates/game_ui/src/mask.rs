//! [`UiMask`]: Unity's Mask and RectMask2D. What is under the object shows
//! only inside its rectangle (Bevy UI's overflow clip, which clicks respect
//! too). A Scroll View clips its content without one.

use bevy::prelude::*;

use crate::rect::RectTransform;

/// Clips what is under this object to its rectangle (Unity's Mask /
/// RectMask2D; Bevy UI clips to rectangles, so both are this one).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiMask {
    /// Draw the object's own image (Unity's Show Mask Graphic); off, the
    /// object only clips (its image still takes clicks when it is a raycast
    /// target).
    pub show_mask_graphic: bool,
}

impl Default for UiMask {
    fn default() -> Self {
        Self { show_mask_graphic: true }
    }
}

impl UiMask {
    /// The colour the object's image draws with under this mask.
    pub fn graphic_color(mask: Option<&UiMask>, color: Color) -> Color {
        match mask {
            Some(m) if !m.show_mask_graphic => color.with_alpha(0.0),
            _ => color,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_mask_graphic_draws_nothing() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        assert_eq!(UiMask::graphic_color(None, red), red);
        assert_eq!(UiMask::graphic_color(Some(&UiMask::default()), red), red);
        let hidden = UiMask { show_mask_graphic: false };
        assert_eq!(UiMask::graphic_color(Some(&hidden), red).alpha(), 0.0);
    }
}
