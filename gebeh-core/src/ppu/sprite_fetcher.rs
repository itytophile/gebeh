use arrayvec::ArrayVec;

use crate::{
    Cgb,
    addresses::VIDEO_RAM,
    ppu::{
        LcdControl, PpuState, Sprite, TILE_LENGTH, Tile, TileAttributes, TileVramObj,
        fifos::{CgbFifos, DmgFifos},
        renderer::RenderingState,
        vram::VRAM_BANK_SIZE,
    },
};

#[derive(Clone)]
pub enum SpriteFetcher {
    // we have access to the object tile_index so it's useless to have it here
    FetchingTileLow { delay: u8 },
    FetchingTileHigh { one_dot_delay: bool, tile_low: u8 },
    Ready([u8; 2]),
}

impl Default for SpriteFetcher {
    fn default() -> Self {
        Self::FetchingTileLow { delay: 0 }
    }
}

impl SpriteFetcher {
    #[allow(clippy::too_many_arguments)]
    pub fn execute(
        &mut self,
        // the cursor is in the same "space" as the sprites x coordinates
        // it can be negative if there is some scrolling
        cursor: i16,
        rendering_state: &mut RenderingState,
        fifos: &mut DmgFifos,
        objects: &mut ArrayVec<Sprite, 10>,
        lcd_control: LcdControl,
        vram_bank: &[u8; VRAM_BANK_SIZE],
        ly: u8,
    ) {
        use SpriteFetcher::*;

        if let Ready(tile) = *self {
            let obj = objects.pop().unwrap();
            fifos.load_sprite(
                if obj.attributes.contains(TileAttributes::X_FLIP) {
                    [tile[0].reverse_bits(), tile[1].reverse_bits()]
                } else {
                    tile
                },
                obj.attributes,
            );
            rendering_state.is_shifting = true;
            *self = FetchingTileLow { delay: 0 };
        }

        let Some(obj) = objects.last() else {
            return;
        };

        if i16::from(obj.x) != cursor {
            return;
        }

        let is_obj_canceled = !lcd_control.contains(LcdControl::OBJ_ENABLE);

        rendering_state.is_shifting = is_obj_canceled;

        if is_obj_canceled {
            objects.pop();
            *self = FetchingTileLow { delay: 0 };
            return;
        }

        // stop if background fifo empty to not begin the fetch before the end of the dummy fetch
        if !rendering_state.is_sprite_fetching_enable || fifos.is_background_empty() {
            return;
        }

        // 0 -> fetch tile index
        // 1 -> fetch tile index
        // 2 -> fetch tile low
        // 3 -> fetch tile low
        // 4 -> fetch tile high
        // 5 -> fetch tile high (end)

        *self = match *self {
            FetchingTileLow { delay: 3 } => FetchingTileHigh {
                one_dot_delay: false,
                tile_low: get_object_tile_line(
                    obj,
                    lcd_control.contains(LcdControl::OBJ_SIZE),
                    vram_bank,
                    ly,
                )[0],
            },
            FetchingTileLow { delay } => FetchingTileLow { delay: delay + 1 },
            FetchingTileHigh {
                one_dot_delay: false,
                tile_low,
            } => FetchingTileHigh {
                one_dot_delay: true,
                tile_low,
            },
            FetchingTileHigh {
                one_dot_delay: true,
                tile_low,
            } => {
                // we have to fetch the tile line in two steps because the LcdControl::OBJ_SIZE
                // can be changed between fetches (don't know if it works exactly like this)
                Ready([
                    tile_low,
                    get_object_tile_line(
                        obj,
                        lcd_control.contains(LcdControl::OBJ_SIZE),
                        vram_bank,
                        ly,
                    )[1],
                ])
            }
            Ready(_) => unreachable!(),
        };
    }
}

#[derive(Clone)]
pub enum CgbSpriteFetcher {
    // we have access to the object tile_index so it's useless to have it here
    FetchingTileLow { delay: u8 },
    FetchingTileHigh { one_dot_delay: bool, tile_low: u8 },
    Ready([u8; 2]),
}

impl Default for CgbSpriteFetcher {
    fn default() -> Self {
        Self::FetchingTileLow { delay: 0 }
    }
}

impl CgbSpriteFetcher {
    #[allow(clippy::too_many_arguments)]
    pub fn execute(
        &mut self,
        // the cursor is in the same "space" as the sprites x coordinates
        // it can be negative if there is some scrolling
        cursor: i16,
        rendering_state: &mut RenderingState,
        fifos: &mut CgbFifos,
        objects: &mut ArrayVec<(u8, Sprite), 10>,
        ppu_state: &PpuState<Cgb>,
        ly: u8,
    ) {
        use CgbSpriteFetcher::*;

        if let Ready(tile) = *self {
            let (oam_index, obj) = objects.pop().unwrap();
            fifos.load_sprite(
                if obj.attributes.contains(TileAttributes::X_FLIP) {
                    [tile[0].reverse_bits(), tile[1].reverse_bits()]
                } else {
                    tile
                },
                obj.attributes,
                oam_index,
                ppu_state.dmg_mode.is_dmg_style(),
                ppu_state.dmg_mode.is_dmg_compatible(),
            );
            rendering_state.is_shifting = true;
            *self = FetchingTileLow { delay: 0 };
        }

        let Some((_, obj)) = objects.last() else {
            return;
        };

        if i16::from(obj.x) != cursor {
            return;
        }

        rendering_state.is_shifting = false;

        // stop if background fifo empty to not begin the fetch before the end of the dummy fetch
        if !rendering_state.is_sprite_fetching_enable || fifos.is_background_empty() {
            return;
        }

        // 0 -> fetch tile index
        // 1 -> fetch tile index
        // 2 -> fetch tile low
        // 3 -> fetch tile low
        // 4 -> fetch tile high
        // 5 -> fetch tile high (end)

        let vram_bank = &ppu_state.video_ram.get_inner()
            [usize::from(obj.attributes.contains(TileAttributes::CGB_BANK))];

        *self = match *self {
            FetchingTileLow { delay: 3 } => FetchingTileHigh {
                one_dot_delay: false,
                tile_low: get_object_tile_line(
                    obj,
                    ppu_state
                        .lcd_controls
                        .get_by_age(3)
                        .contains(LcdControl::OBJ_SIZE),
                    vram_bank,
                    ly,
                )[0],
            },
            FetchingTileLow { delay } => {
                if delay == 0
                    && !ppu_state
                        .lcd_controls
                        .get_by_age(1)
                        .contains(LcdControl::OBJ_ENABLE)
                {
                    // object fetch canceled
                    // different on cgb because I don't pass a mealybug test
                    // Trying things at random here
                    objects.pop();
                    rendering_state.is_shifting = true;
                    FetchingTileLow { delay: 0 }
                } else {
                    FetchingTileLow { delay: delay + 1 }
                }
            }
            FetchingTileHigh {
                one_dot_delay: false,
                tile_low,
            } => FetchingTileHigh {
                one_dot_delay: true,
                tile_low,
            },
            FetchingTileHigh {
                one_dot_delay: true,
                tile_low,
            } => {
                // we have to fetch the tile line in two steps because the LcdControl::OBJ_SIZE
                // can be changed between fetches (don't know if it works exactly like this)
                Ready([
                    tile_low,
                    get_object_tile_line(
                        obj,
                        ppu_state
                            .lcd_controls
                            .get_by_age(3)
                            .contains(LcdControl::OBJ_SIZE),
                        vram_bank,
                        ly,
                    )[1],
                ])
            }
            Ready(_) => unreachable!(),
        };
    }
}

#[must_use]
fn get_object_tile_line(
    obj: &Sprite,
    is_big: bool,
    vram_bank: &[u8; VRAM_BANK_SIZE],
    ly: u8,
) -> [u8; 2] {
    let y_flip = obj.attributes.contains(TileAttributes::Y_FLIP);
    let tile_index = (obj.tile_index & if is_big { 0xfe } else { 0xff })
        + (is_big && (ly + 8 >= obj.y) != y_flip) as u8;
    let tile = get_object_tile(
        vram_bank[usize::from(0x8000 - VIDEO_RAM)..usize::from(0x9000 - VIDEO_RAM)]
            .try_into()
            .unwrap(),
        tile_index,
    );
    let mut y = (ly + 16 - obj.y) % 8;
    y = if y_flip { 7 - y } else { y };

    get_line_from_tile(tile, y)
}

// https://gbdev.io/pandocs/Tile_Data.html#vram-tile-data
#[must_use]
fn get_object_tile(vram: &TileVramObj, index: u8) -> &Tile {
    let base = usize::from(index) * usize::from(TILE_LENGTH);
    vram[base..base + usize::from(TILE_LENGTH)]
        .try_into()
        .unwrap()
}

pub fn get_line_from_tile(tile: &Tile, y: u8) -> [u8; 2] {
    assert!(y < 8);
    tile[usize::from(y * 2)..usize::from((y + 1) * 2)]
        .try_into()
        .unwrap()
}
