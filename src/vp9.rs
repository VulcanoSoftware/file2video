//! Writes VP9 video streams: waves with exact strengths over a picture that
//! the viewer never sees on its own.
//!
//! VP9 can store pictures without showing them. So the background is stored
//! once, by an ordinary encoder, and every frame with data only contains the
//! data itself, on top of that clean picture. An encoder that sees nothing but
//! the finished frames has to pay for the noise again and again.
//!
//! This also needs fewer bits than the H.264 in `avc.rs`, because a frame says
//! how likely everything in it is.
//!
//! Every frame is error resilient, which means that nothing in it depends on
//! the chances and motion of other frames. That is what makes it possible to
//! put frames in between those of another encoder.

use crate::avc::Bits;
use rayon::prelude::*;

/// Where hidden pictures are kept, out of the way of ordinary encoders, which
/// use the first three places.
pub const HIDDEN: u32 = 6;
/// Where a picture is kept that is shown again.
const SHOWN: u32 = 7;

/// Pixels along the side of a block, and the values in it.
const SIDE: usize = 8;
pub const AREA: usize = SIDE * SIDE;
/// Blocks along the side of the largest unit.
const UNIT: usize = 8;

/// Places of the chances in one list, in groups.
const SKIP: usize = 0;
const MODE: usize = SKIP + 3;
const INTER: usize = MODE + 21;
const SOURCE: usize = INTER + 4;
const SPLIT: usize = SOURCE + 10;
const VALUES: usize = SPLIT + 48;
const COLOURS: usize = VALUES + 99;
const SMALL_COLOURS: usize = COLOURS + 99;
const PART: usize = SMALL_COLOURS + 9;
const CHANCES: usize = PART + PARTS - 1;
type Chances = [u8; CHANCES];
/// How many qualities one frame can have.
pub const PARTS: usize = 4;
/// A chance changes at least this rarely.
const RARELY: u8 = 252;
const EVEN: u8 = 128;

const SPLITS: [[u8; 3]; 16] = [
    [199, 122, 141],
    [147, 63, 159],
    [148, 133, 118],
    [121, 104, 114],
    [174, 73, 87],
    [92, 41, 83],
    [82, 99, 50],
    [53, 39, 39],
    [177, 58, 59],
    [68, 26, 63],
    [52, 79, 25],
    [17, 14, 12],
    [222, 34, 30],
    [72, 16, 44],
    [58, 32, 12],
    [10, 7, 6],
];
/// The same for key frames.
const KEY_SPLITS: [[u8; 3]; 16] = [
    [158, 97, 94],
    [93, 24, 99],
    [85, 119, 44],
    [62, 59, 67],
    [149, 53, 53],
    [94, 20, 48],
    [83, 53, 24],
    [52, 18, 18],
    [150, 40, 39],
    [78, 12, 26],
    [67, 33, 11],
    [24, 7, 5],
    [174, 35, 49],
    [68, 11, 27],
    [57, 15, 9],
    [12, 3, 3],
];
const MODES: [[u8; 3]; 7] = [
    [2, 173, 34],
    [7, 145, 85],
    [7, 166, 63],
    [7, 94, 66],
    [8, 64, 46],
    [17, 81, 31],
    [25, 29, 30],
];
const SKIPS: [u8; 3] = [192, 128, 64];
/// Chances of values in the brightness, by band and context.
const LIGHT: [[u8; 3]; 33] = [
    [202, 105, 245],
    [108, 106, 216],
    [18, 90, 144],
    [33, 172, 219],
    [64, 149, 206],
    [14, 117, 177],
    [5, 90, 141],
    [2, 61, 95],
    [1, 37, 57],
    [33, 179, 220],
    [11, 140, 198],
    [1, 89, 148],
    [1, 60, 104],
    [1, 33, 57],
    [1, 12, 21],
    [30, 181, 221],
    [8, 141, 198],
    [1, 87, 145],
    [1, 58, 100],
    [1, 31, 55],
    [1, 12, 20],
    [32, 186, 224],
    [7, 142, 198],
    [1, 86, 143],
    [1, 58, 100],
    [1, 31, 55],
    [1, 12, 22],
    [57, 192, 227],
    [20, 143, 204],
    [3, 96, 154],
    [1, 68, 112],
    [1, 42, 69],
    [1, 19, 32],
];
/// The same for the colours.
const COLOUR: [[u8; 3]; 33] = [
    [225, 86, 251],
    [144, 104, 235],
    [42, 99, 181],
    [85, 175, 239],
    [112, 165, 229],
    [29, 136, 200],
    [12, 103, 162],
    [6, 77, 123],
    [2, 53, 84],
    [75, 183, 239],
    [30, 155, 221],
    [3, 106, 171],
    [1, 74, 128],
    [1, 44, 76],
    [1, 17, 28],
    [73, 185, 240],
    [27, 159, 222],
    [2, 107, 172],
    [1, 75, 127],
    [1, 42, 73],
    [1, 17, 29],
    [62, 190, 238],
    [21, 159, 222],
    [2, 107, 172],
    [1, 72, 122],
    [1, 40, 71],
    [1, 18, 32],
    [61, 199, 240],
    [27, 161, 226],
    [4, 113, 180],
    [1, 76, 129],
    [1, 46, 80],
    [1, 23, 41],
];
/// The chances of the parts of large values, for every chance of a one.
const LARGE: [[u8; 8]; 255] = [
    [3, 86, 128, 6, 86, 23, 88, 29],
    [6, 86, 128, 11, 87, 42, 91, 52],
    [9, 86, 129, 17, 88, 61, 94, 76],
    [12, 86, 129, 22, 88, 77, 97, 93],
    [15, 87, 129, 28, 89, 93, 100, 110],
    [17, 87, 129, 33, 90, 105, 103, 123],
    [20, 88, 130, 38, 91, 118, 106, 136],
    [23, 88, 130, 43, 91, 128, 108, 146],
    [26, 89, 131, 48, 92, 139, 111, 156],
    [28, 89, 131, 53, 93, 147, 114, 163],
    [31, 90, 131, 58, 94, 156, 117, 171],
    [34, 90, 131, 62, 94, 163, 119, 177],
    [37, 90, 132, 66, 95, 171, 122, 184],
    [39, 90, 132, 70, 96, 177, 124, 189],
    [42, 91, 132, 75, 97, 183, 127, 194],
    [44, 91, 132, 79, 97, 188, 129, 198],
    [47, 92, 133, 83, 98, 193, 132, 202],
    [49, 92, 133, 86, 99, 197, 134, 205],
    [52, 93, 133, 90, 100, 201, 137, 208],
    [54, 93, 133, 94, 100, 204, 139, 211],
    [57, 94, 134, 98, 101, 208, 142, 214],
    [59, 94, 134, 101, 102, 211, 144, 216],
    [62, 94, 135, 105, 103, 214, 146, 218],
    [64, 94, 135, 108, 103, 216, 148, 220],
    [66, 95, 135, 111, 104, 219, 151, 222],
    [68, 95, 135, 114, 105, 221, 153, 223],
    [71, 96, 136, 117, 106, 224, 155, 225],
    [73, 96, 136, 120, 106, 225, 157, 226],
    [76, 97, 136, 123, 107, 227, 159, 228],
    [78, 97, 136, 126, 108, 229, 160, 229],
    [80, 98, 137, 129, 109, 231, 162, 231],
    [82, 98, 137, 131, 109, 232, 164, 232],
    [84, 98, 138, 134, 110, 234, 166, 233],
    [86, 98, 138, 137, 111, 235, 168, 234],
    [89, 99, 138, 140, 112, 236, 170, 235],
    [91, 99, 138, 142, 112, 237, 171, 235],
    [93, 100, 139, 145, 113, 238, 173, 236],
    [95, 100, 139, 147, 114, 239, 174, 237],
    [97, 101, 140, 149, 115, 240, 176, 238],
    [99, 101, 140, 151, 115, 241, 177, 238],
    [101, 102, 140, 154, 116, 242, 179, 239],
    [103, 102, 140, 156, 117, 242, 180, 239],
    [105, 103, 141, 158, 118, 243, 182, 240],
    [107, 103, 141, 160, 118, 243, 183, 240],
    [109, 104, 141, 162, 119, 244, 185, 241],
    [111, 104, 141, 164, 119, 244, 186, 241],
    [113, 104, 142, 166, 120, 245, 187, 242],
    [114, 104, 142, 168, 121, 245, 188, 242],
    [116, 105, 143, 170, 122, 246, 190, 243],
    [118, 105, 143, 171, 122, 246, 191, 243],
    [120, 106, 143, 173, 123, 247, 192, 244],
    [121, 106, 143, 175, 124, 247, 193, 244],
    [123, 107, 144, 177, 125, 248, 195, 244],
    [125, 107, 144, 178, 125, 248, 196, 244],
    [127, 108, 145, 180, 126, 249, 197, 245],
    [128, 108, 145, 181, 127, 249, 198, 245],
    [130, 109, 145, 183, 128, 249, 199, 245],
    [132, 109, 145, 184, 128, 249, 200, 245],
    [134, 110, 146, 186, 129, 250, 201, 246],
    [135, 110, 146, 187, 130, 250, 202, 246],
    [137, 111, 147, 189, 131, 251, 203, 246],
    [138, 111, 147, 190, 131, 251, 204, 246],
    [140, 112, 147, 192, 132, 251, 205, 247],
    [141, 112, 147, 193, 132, 251, 206, 247],
    [143, 113, 148, 194, 133, 251, 207, 247],
    [144, 113, 148, 195, 134, 251, 207, 247],
    [146, 114, 149, 197, 135, 252, 208, 248],
    [147, 114, 149, 198, 135, 252, 209, 248],
    [149, 115, 149, 199, 136, 252, 210, 248],
    [150, 115, 149, 200, 137, 252, 210, 248],
    [152, 115, 150, 201, 138, 252, 211, 248],
    [153, 115, 150, 202, 138, 252, 212, 248],
    [155, 116, 151, 204, 139, 253, 213, 249],
    [156, 116, 151, 205, 139, 253, 213, 249],
    [158, 117, 151, 206, 140, 253, 214, 249],
    [159, 117, 151, 207, 141, 253, 215, 249],
    [161, 118, 152, 208, 142, 253, 216, 249],
    [162, 118, 152, 209, 142, 253, 216, 249],
    [163, 119, 153, 210, 143, 253, 217, 249],
    [164, 119, 153, 211, 143, 253, 217, 249],
    [166, 120, 153, 212, 144, 254, 218, 250],
    [167, 120, 153, 212, 145, 254, 219, 250],
    [168, 121, 154, 213, 146, 254, 220, 250],
    [169, 121, 154, 214, 146, 254, 220, 250],
    [171, 122, 155, 215, 147, 254, 221, 250],
    [172, 122, 155, 216, 147, 254, 221, 250],
    [173, 123, 155, 217, 148, 254, 222, 250],
    [174, 123, 155, 217, 149, 254, 222, 250],
    [176, 124, 156, 218, 150, 254, 223, 250],
    [177, 124, 156, 219, 150, 254, 223, 250],
    [178, 125, 157, 220, 151, 254, 224, 251],
    [179, 125, 157, 220, 151, 254, 224, 251],
    [180, 126, 157, 221, 152, 254, 225, 251],
    [181, 126, 157, 221, 152, 254, 225, 251],
    [183, 127, 158, 222, 153, 254, 226, 251],
    [184, 127, 158, 223, 154, 254, 226, 251],
    [185, 128, 159, 224, 155, 255, 227, 251],
    [186, 128, 159, 224, 155, 255, 227, 251],
    [187, 129, 160, 225, 156, 255, 228, 251],
    [188, 130, 160, 225, 156, 255, 228, 251],
    [189, 131, 160, 226, 157, 255, 228, 251],
    [190, 131, 160, 226, 158, 255, 228, 251],
    [191, 132, 161, 227, 159, 255, 229, 251],
    [192, 132, 161, 227, 159, 255, 229, 251],
    [193, 133, 162, 228, 160, 255, 230, 252],
    [194, 133, 162, 229, 160, 255, 230, 252],
    [195, 134, 163, 230, 161, 255, 231, 252],
    [196, 134, 163, 230, 161, 255, 231, 252],
    [197, 135, 163, 231, 162, 255, 231, 252],
    [198, 135, 163, 231, 162, 255, 231, 252],
    [199, 136, 164, 232, 163, 255, 232, 252],
    [200, 136, 164, 232, 164, 255, 232, 252],
    [201, 137, 165, 233, 165, 255, 233, 252],
    [201, 137, 165, 233, 165, 255, 233, 252],
    [202, 138, 166, 233, 166, 255, 233, 252],
    [203, 138, 166, 233, 166, 255, 233, 252],
    [204, 139, 166, 234, 167, 255, 234, 252],
    [205, 139, 166, 234, 167, 255, 234, 252],
    [206, 140, 167, 235, 168, 255, 235, 252],
    [206, 140, 167, 235, 168, 255, 235, 252],
    [207, 141, 168, 236, 169, 255, 235, 252],
    [208, 141, 168, 236, 170, 255, 235, 252],
    [209, 142, 169, 237, 171, 255, 236, 252],
    [209, 143, 169, 237, 171, 255, 236, 252],
    [210, 144, 169, 237, 172, 255, 236, 252],
    [211, 144, 169, 237, 172, 255, 236, 252],
    [212, 145, 170, 238, 173, 255, 237, 252],
    [213, 145, 170, 238, 173, 255, 237, 252],
    [214, 146, 171, 239, 174, 255, 237, 253],
    [214, 146, 171, 239, 174, 255, 237, 253],
    [215, 147, 172, 240, 175, 255, 238, 253],
    [215, 147, 172, 240, 175, 255, 238, 253],
    [216, 148, 173, 240, 176, 255, 238, 253],
    [217, 148, 173, 240, 176, 255, 238, 253],
    [218, 149, 173, 241, 177, 255, 239, 253],
    [218, 149, 173, 241, 178, 255, 239, 253],
    [219, 150, 174, 241, 179, 255, 239, 253],
    [219, 151, 174, 241, 179, 255, 239, 253],
    [220, 152, 175, 242, 180, 255, 240, 253],
    [221, 152, 175, 242, 180, 255, 240, 253],
    [222, 153, 176, 242, 181, 255, 240, 253],
    [222, 153, 176, 242, 181, 255, 240, 253],
    [223, 154, 177, 243, 182, 255, 240, 253],
    [223, 154, 177, 243, 182, 255, 240, 253],
    [224, 155, 178, 244, 183, 255, 241, 253],
    [224, 155, 178, 244, 183, 255, 241, 253],
    [225, 156, 178, 244, 184, 255, 241, 253],
    [225, 157, 178, 244, 184, 255, 241, 253],
    [226, 158, 179, 244, 185, 255, 242, 253],
    [227, 158, 179, 244, 185, 255, 242, 253],
    [228, 159, 180, 245, 186, 255, 242, 253],
    [228, 159, 180, 245, 186, 255, 242, 253],
    [229, 160, 181, 245, 187, 255, 242, 253],
    [229, 160, 181, 245, 187, 255, 242, 253],
    [230, 161, 182, 246, 188, 255, 243, 253],
    [230, 162, 182, 246, 188, 255, 243, 253],
    [231, 163, 183, 246, 189, 255, 243, 253],
    [231, 163, 183, 246, 189, 255, 243, 253],
    [232, 164, 184, 247, 190, 255, 243, 253],
    [232, 164, 184, 247, 190, 255, 243, 253],
    [233, 165, 185, 247, 191, 255, 244, 253],
    [233, 165, 185, 247, 191, 255, 244, 253],
    [234, 166, 185, 247, 192, 255, 244, 253],
    [234, 167, 185, 247, 192, 255, 244, 253],
    [235, 168, 186, 248, 193, 255, 244, 253],
    [235, 168, 186, 248, 193, 255, 244, 253],
    [236, 169, 187, 248, 194, 255, 244, 253],
    [236, 169, 187, 248, 194, 255, 244, 253],
    [236, 170, 188, 248, 195, 255, 245, 253],
    [236, 170, 188, 248, 195, 255, 245, 253],
    [237, 171, 189, 249, 196, 255, 245, 254],
    [237, 172, 189, 249, 196, 255, 245, 254],
    [238, 173, 190, 249, 197, 255, 245, 254],
    [238, 173, 190, 249, 197, 255, 245, 254],
    [239, 174, 191, 249, 198, 255, 245, 254],
    [239, 174, 191, 249, 198, 255, 245, 254],
    [240, 175, 192, 249, 199, 255, 246, 254],
    [240, 176, 192, 249, 199, 255, 246, 254],
    [240, 177, 193, 250, 200, 255, 246, 254],
    [240, 177, 193, 250, 200, 255, 246, 254],
    [241, 178, 194, 250, 201, 255, 246, 254],
    [241, 178, 194, 250, 201, 255, 246, 254],
    [242, 179, 195, 250, 202, 255, 246, 254],
    [242, 180, 195, 250, 202, 255, 246, 254],
    [242, 181, 196, 250, 203, 255, 247, 254],
    [242, 181, 196, 250, 203, 255, 247, 254],
    [243, 182, 197, 251, 204, 255, 247, 254],
    [243, 183, 197, 251, 204, 255, 247, 254],
    [244, 184, 198, 251, 205, 255, 247, 254],
    [244, 184, 198, 251, 205, 255, 247, 254],
    [244, 185, 199, 251, 206, 255, 247, 254],
    [244, 185, 199, 251, 206, 255, 247, 254],
    [245, 186, 200, 251, 207, 255, 247, 254],
    [245, 187, 200, 251, 207, 255, 247, 254],
    [246, 188, 201, 252, 207, 255, 248, 254],
    [246, 188, 201, 252, 207, 255, 248, 254],
    [246, 189, 202, 252, 208, 255, 248, 254],
    [246, 190, 202, 252, 208, 255, 248, 254],
    [247, 191, 203, 252, 209, 255, 248, 254],
    [247, 191, 203, 252, 209, 255, 248, 254],
    [247, 192, 204, 252, 210, 255, 248, 254],
    [247, 193, 204, 252, 210, 255, 248, 254],
    [248, 194, 205, 252, 211, 255, 248, 254],
    [248, 194, 205, 252, 211, 255, 248, 254],
    [248, 195, 206, 252, 212, 255, 249, 254],
    [248, 196, 206, 252, 212, 255, 249, 254],
    [249, 197, 207, 253, 213, 255, 249, 254],
    [249, 197, 207, 253, 213, 255, 249, 254],
    [249, 198, 208, 253, 214, 255, 249, 254],
    [249, 199, 209, 253, 214, 255, 249, 254],
    [250, 200, 210, 253, 215, 255, 249, 254],
    [250, 200, 210, 253, 215, 255, 249, 254],
    [250, 201, 211, 253, 215, 255, 249, 254],
    [250, 202, 211, 253, 215, 255, 249, 254],
    [250, 203, 212, 253, 216, 255, 249, 254],
    [250, 203, 212, 253, 216, 255, 249, 254],
    [251, 204, 213, 253, 217, 255, 250, 254],
    [251, 205, 213, 253, 217, 255, 250, 254],
    [251, 206, 214, 254, 218, 255, 250, 254],
    [251, 206, 215, 254, 218, 255, 250, 254],
    [252, 207, 216, 254, 219, 255, 250, 254],
    [252, 208, 216, 254, 219, 255, 250, 254],
    [252, 209, 217, 254, 220, 255, 250, 254],
    [252, 210, 217, 254, 220, 255, 250, 254],
    [252, 211, 218, 254, 221, 255, 250, 254],
    [252, 212, 218, 254, 221, 255, 250, 254],
    [253, 213, 219, 254, 222, 255, 250, 254],
    [253, 213, 220, 254, 222, 255, 250, 254],
    [253, 214, 221, 254, 223, 255, 250, 254],
    [253, 215, 221, 254, 223, 255, 250, 254],
    [253, 216, 222, 254, 224, 255, 251, 254],
    [253, 217, 223, 254, 224, 255, 251, 254],
    [253, 218, 224, 254, 225, 255, 251, 254],
    [253, 219, 224, 254, 225, 255, 251, 254],
    [254, 220, 225, 254, 225, 255, 251, 254],
    [254, 221, 226, 254, 225, 255, 251, 254],
    [254, 222, 227, 255, 226, 255, 251, 254],
    [254, 223, 227, 255, 226, 255, 251, 254],
    [254, 224, 228, 255, 227, 255, 251, 254],
    [254, 225, 229, 255, 227, 255, 251, 254],
    [254, 226, 230, 255, 228, 255, 251, 254],
    [254, 227, 230, 255, 229, 255, 251, 254],
    [255, 228, 231, 255, 230, 255, 251, 254],
    [255, 229, 232, 255, 230, 255, 251, 254],
    [255, 230, 233, 255, 231, 255, 252, 254],
    [255, 231, 234, 255, 231, 255, 252, 254],
    [255, 232, 235, 255, 232, 255, 252, 254],
    [255, 233, 236, 255, 232, 255, 252, 254],
    [255, 235, 237, 255, 233, 255, 252, 254],
    [255, 236, 238, 255, 234, 255, 252, 254],
    [255, 238, 240, 255, 235, 255, 252, 255],
    [255, 239, 241, 255, 235, 255, 252, 254],
    [255, 241, 243, 255, 236, 255, 252, 254],
    [255, 243, 245, 255, 237, 255, 252, 254],
    [255, 246, 247, 255, 239, 255, 253, 255],
];
/// Quantiser steps, in eighths, by quality.
const STEPS: [u16; 256] = [
    4, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30,
    31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54,
    55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78,
    79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101,
    102, 104, 106, 108, 110, 112, 114, 116, 118, 120, 122, 124, 126, 128, 130, 132, 134, 136, 138,
    140, 142, 144, 146, 148, 150, 152, 155, 158, 161, 164, 167, 170, 173, 176, 179, 182, 185, 188,
    191, 194, 197, 200, 203, 207, 211, 215, 219, 223, 227, 231, 235, 239, 243, 247, 251, 255, 260,
    265, 270, 275, 280, 285, 290, 295, 300, 305, 311, 317, 323, 329, 335, 341, 347, 353, 359, 366,
    373, 380, 387, 394, 401, 408, 416, 424, 432, 440, 448, 456, 465, 474, 483, 492, 501, 510, 520,
    530, 540, 550, 560, 571, 582, 593, 604, 615, 627, 639, 651, 663, 676, 689, 702, 715, 729, 743,
    757, 771, 786, 801, 816, 832, 848, 864, 881, 898, 915, 933, 951, 969, 988, 1007, 1026, 1046,
    1066, 1087, 1108, 1129, 1151, 1173, 1196, 1219, 1243, 1267, 1292, 1317, 1343, 1369, 1396, 1423,
    1451, 1479, 1508, 1537, 1567, 1597, 1628, 1660, 1692, 1725, 1759, 1793, 1828,
];
/// The same for the average of a block.
const DC_STEPS: [u16; 256] = [
    4, 8, 8, 9, 10, 11, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 23, 24, 25, 26, 26, 27,
    28, 29, 30, 31, 32, 32, 33, 34, 35, 36, 37, 38, 38, 39, 40, 41, 42, 43, 43, 44, 45, 46, 47, 48,
    48, 49, 50, 51, 52, 53, 53, 54, 55, 56, 57, 57, 58, 59, 60, 61, 62, 62, 63, 64, 65, 66, 66, 67,
    68, 69, 70, 70, 71, 72, 73, 74, 74, 75, 76, 77, 78, 78, 79, 80, 81, 81, 82, 83, 84, 85, 85, 87,
    88, 90, 92, 93, 95, 96, 98, 99, 101, 102, 104, 105, 107, 108, 110, 111, 113, 114, 116, 117,
    118, 120, 121, 123, 125, 127, 129, 131, 134, 136, 138, 140, 142, 144, 146, 148, 150, 152, 154,
    156, 158, 161, 164, 166, 169, 172, 174, 177, 180, 182, 185, 187, 190, 192, 195, 199, 202, 205,
    208, 211, 214, 217, 220, 223, 226, 230, 233, 237, 240, 243, 247, 250, 253, 257, 261, 265, 269,
    272, 276, 280, 284, 288, 292, 296, 300, 304, 309, 313, 317, 322, 326, 330, 335, 340, 344, 349,
    354, 359, 364, 369, 374, 379, 384, 389, 395, 400, 406, 411, 417, 423, 429, 435, 441, 447, 454,
    461, 467, 475, 482, 489, 497, 505, 513, 522, 530, 539, 549, 559, 569, 579, 590, 602, 614, 626,
    640, 654, 668, 684, 700, 717, 736, 755, 775, 796, 819, 843, 869, 896, 925, 955, 988, 1022,
    1058, 1098, 1139, 1184, 1232, 1282, 1336,
];
/// The order of the values in a block, as places in rows.
pub const SCAN: [u8; 64] = [
    0, 8, 1, 16, 9, 2, 17, 24, 10, 3, 18, 25, 32, 11, 4, 26, 33, 19, 40, 12, 34, 27, 5, 41, 20, 48,
    13, 35, 42, 28, 21, 6, 49, 56, 36, 43, 29, 7, 14, 50, 57, 44, 22, 37, 15, 51, 58, 30, 45, 23,
    52, 59, 38, 31, 60, 53, 46, 39, 61, 54, 47, 62, 55, 63,
];
/// The two values that tell most about the next one.
const NEIGHBOURS: [[u8; 2]; 64] = [
    [0, 0],
    [0, 0],
    [0, 0],
    [8, 8],
    [1, 8],
    [1, 1],
    [9, 16],
    [16, 16],
    [2, 9],
    [2, 2],
    [10, 17],
    [17, 24],
    [24, 24],
    [3, 10],
    [3, 3],
    [18, 25],
    [25, 32],
    [11, 18],
    [32, 32],
    [4, 11],
    [26, 33],
    [19, 26],
    [4, 4],
    [33, 40],
    [12, 19],
    [40, 40],
    [5, 12],
    [27, 34],
    [34, 41],
    [20, 27],
    [13, 20],
    [5, 5],
    [41, 48],
    [48, 48],
    [28, 35],
    [35, 42],
    [21, 28],
    [6, 6],
    [6, 13],
    [42, 49],
    [49, 56],
    [36, 43],
    [14, 21],
    [29, 36],
    [7, 14],
    [43, 50],
    [50, 57],
    [22, 29],
    [37, 44],
    [15, 22],
    [44, 51],
    [51, 58],
    [30, 37],
    [23, 30],
    [52, 59],
    [45, 52],
    [38, 45],
    [31, 38],
    [53, 60],
    [46, 53],
    [39, 46],
    [54, 61],
    [47, 54],
    [55, 62],
];
/// The order in which changes of a chance are numbered.
const DISTANCES: [u8; 254] = [
    7, 20, 33, 46, 59, 72, 85, 98, 111, 124, 137, 150, 163, 176, 189, 202, 215, 228, 241, 254, 1,
    2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 54,
    55, 56, 57, 58, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 73, 74, 75, 76, 77, 78, 79, 80,
    81, 82, 83, 84, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 99, 100, 101, 102, 103, 104,
    105, 106, 107, 108, 109, 110, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 125,
    126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 138, 139, 140, 141, 142, 143, 144, 145,
    146, 147, 148, 149, 151, 152, 153, 154, 155, 156, 157, 158, 159, 160, 161, 162, 164, 165, 166,
    167, 168, 169, 170, 171, 172, 173, 174, 175, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186,
    187, 188, 190, 191, 192, 193, 194, 195, 196, 197, 198, 199, 200, 201, 203, 204, 205, 206, 207,
    208, 209, 210, 211, 212, 213, 214, 216, 217, 218, 219, 220, 221, 222, 223, 224, 225, 226, 227,
    229, 230, 231, 232, 233, 234, 235, 236, 237, 238, 239, 240, 242, 243, 244, 245, 246, 247, 248,
    249, 250, 251, 252, 253,
];

/// The chances that every error resilient frame starts with.
fn defaults() -> Chances {
    let mut out = [0; CHANCES];
    let groups: [(usize, &[u8]); 9] = [
        (SKIP, &SKIPS),
        (MODE, MODES.as_flattened()),
        (INTER, &[9, 102, 187, 225]),
        (SOURCE, &[33, 16, 77, 74, 142, 142, 172, 170, 238, 247]),
        (SPLIT, SPLITS.as_flattened()),
        (VALUES, LIGHT.as_flattened()),
        (COLOURS, COLOUR.as_flattened()),
        (SMALL_COLOURS, &[229, 99, 249, 143, 111, 235, 46, 109, 192]),
        (PART, &[EVEN; PARTS - 1]),
    ];
    for (from, values) in groups {
        out[from..from + values.len()].copy_from_slice(values);
    }
    out
}

/// The arithmetic coder of VP9. A chance is that of a zero, out of 256.
struct Coder {
    /// The bits that are not in `out` yet, and below those the 8 bits that
    /// belong to the range.
    low: u64,
    range: u32,
    waiting: u32,
    out: Vec<u8>,
}

impl Coder {
    fn new() -> Self {
        let mut coder = Self {
            low: 0,
            range: 255,
            waiting: 0,
            out: Vec::new(),
        };
        coder.put(EVEN, false);
        coder
    }

    #[inline(always)]
    fn put(&mut self, chance: u8, bit: bool) {
        let split = 1 + (((self.range - 1) * u32::from(chance)) >> 8);
        let range = if bit {
            self.low += u64::from(split);
            self.range - split
        } else {
            split
        };
        let shift = range.leading_zeros() - 24;
        self.range = range << shift;
        self.low <<= shift;
        self.waiting += shift;
        if self.waiting >= 40 {
            self.flush(4);
        }
    }

    /// Values of at most one, with the steps of their chances.
    #[inline(always)]
    fn put_small(&mut self, steps: &SmallSteps, values: &[i16], mut may_end: bool) {
        // The next value adds less than 28 bits.
        if self.waiting >= 24 {
            self.flush(3);
        }
        let (mut low, mut range, mut waiting) = (self.low, self.range, self.waiting);
        for &value in values {
            let step = steps.0[small_step(range, may_end, value)];
            low = (low << step.shift) + u64::from(step.add);
            range = u32::from(step.range);
            waiting += u32::from(step.shift);
            may_end = value != 0;
            while waiting >= 24 {
                (self.low, self.waiting) = (low, waiting);
                self.flush(3);
                (low, waiting) = (self.low, self.waiting);
            }
        }
        (self.low, self.range, self.waiting) = (low, range, waiting);
    }

    /// A block of ones.
    #[inline(always)]
    fn put_ones(&mut self, ones: &Ones, values: &[i16], neighbours: usize) {
        for (at, value) in values[1..=ONES].iter().enumerate() {
            let step = if at == 0 { neighbours } else { at + 2 };
            // One value adds at most 29 bits, seven for every answer.
            if self.waiting >= 24 {
                self.flush(3);
            }
            let step = ones.0[step][self.range as usize & 127][usize::from(*value < 0)];
            let shift = step >> 8 & 0xff;
            self.low = (self.low << shift) + (step >> 16);
            self.waiting += shift as u32;
            self.range = step as u32 & 0xff;
        }
        if self.waiting >= 40 {
            self.flush(4);
        }
    }

    /// Moves `count` bytes to the output.
    #[inline(never)]
    fn flush(&mut self, count: u32) {
        let keep = 8 + self.waiting - 8 * count;
        let bytes = self.low >> keep;
        if bytes >> (8 * count) != 0 {
            // One more in front, which can go on for a while.
            for byte in self.out.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
        }
        self.out
            .extend_from_slice(&bytes.to_be_bytes()[8 - count as usize..]);
        self.low &= (1 << keep) - 1;
        self.waiting -= 8 * count;
    }

    fn number(&mut self, value: u32, bits: u32) {
        for shift in (0..bits).rev() {
            self.put(EVEN, value >> shift & 1 == 1);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.number(0, 32);
        while self.waiting >= 8 {
            self.flush(1);
        }
        // This would look like the end of a bundle.
        if self.out.last().is_some_and(|last| last & 0xe0 == 0xc0) {
            self.out.push(0);
        }
        self.out
    }
}

/// What one value does to a coder.
#[derive(Clone, Copy, Default)]
struct SmallStep {
    add: u32,
    shift: u8,
    range: u8,
}

/// All steps for values of at most one. Only the range matters for them, so
/// they are known before the frame is written.
struct SmallSteps([SmallStep; 1024]);

/// The place of a step: for a range, whether the block could have ended, and
/// the value.
#[inline(always)]
fn small_step(range: u32, may_end: bool, value: i16) -> usize {
    (range as usize & 127) << 3 | usize::from(may_end) << 2 | (value + 1) as usize & 3
}

impl SmallSteps {
    fn new(chances: [u8; 3]) -> Self {
        let mut steps = [SmallStep::default(); 1024];
        for range in 128..=255 {
            for (may_end, value) in [false, true]
                .into_iter()
                .flat_map(|e| [-1, 0, 1].map(|v| (e, v)))
            {
                let mut coder = Coder {
                    low: 0,
                    range,
                    waiting: 0,
                    out: Vec::new(),
                };
                if may_end {
                    coder.put(chances[0], true);
                }
                coder.put(chances[1], value != 0);
                if value != 0 {
                    coder.put(chances[2], false);
                    coder.put(EVEN, value < 0);
                }
                steps[small_step(range, may_end, value)] = SmallStep {
                    add: coder.low as u32,
                    shift: coder.waiting as u8,
                    range: coder.range as u8,
                };
            }
        }
        Self(steps)
    }
}

/// The waves of a block over a video or over grey: the average brightness is
/// zero, and the next values are all one or minus one.
const ONES: usize = 5;

#[inline(always)]
fn are_ones(values: &[i16]) -> bool {
    let Some((first, rest)) = values.split_first_chunk::<8>() else {
        return false;
    };
    let mut wrong = 0;
    for (value, one) in first.iter().zip(&Ones::BLOCK) {
        wrong |= value.unsigned_abs() ^ one.unsigned_abs();
    }
    wrong == 0 && rest.iter().fold(0, |all, value| all | value) == 0
}

/// A block of ones, by how many of its neighbours are filled.
struct Ones([[[u64; 2]; 128]; 3 + ONES - 1]);

/// Writes down everything that a block says, to find out what `Ones` needs.
#[derive(Default)]
struct Recorder {
    /// Everything up to and including the sign of a value. The rest comes
    /// after the last one.
    values: Vec<Vec<(usize, bool)>>,
    rest: Vec<(usize, bool)>,
}

impl Sink for Recorder {
    fn say(&mut self, chance: usize, bit: bool) {
        self.rest.push((chance, bit));
    }

    fn say_large(&mut self, _: usize, _: usize, _: bool) {
        unreachable!("the values are one");
    }

    fn say_fixed(&mut self, _: u8, _: bool) {
        self.values.push(std::mem::take(&mut self.rest));
    }

    fn say_small(&mut self, _: &[i16], _: bool) {
        unreachable!("only for blocks that end late");
    }

    fn say_ones(&mut self, values: &[i16], neighbours: usize) {
        say_each(self, values, Ends::Early, neighbours);
    }
}

impl Ones {
    /// The values of such a block.
    const BLOCK: [i16; AREA] = {
        let mut out = [0; AREA];
        let mut at = 1;
        while at <= ONES {
            out[at] = 1;
            at += 1;
        }
        out
    };

    fn new(chances: &Chances) -> Self {
        let mut out = [[[0; 2]; 128]; 3 + ONES - 1];
        for neighbours in 0..3 {
            let mut said = Recorder::default();
            said.say_ones(&Self::BLOCK, neighbours);
            for (index, value) in said.values.iter().enumerate() {
                // Only the first value depends on the neighbours.
                let step = if index == 0 { neighbours } else { index + 2 };
                let rest = if index + 1 == ONES {
                    &said.rest[..]
                } else {
                    &[]
                };
                for (range, steps) in (128..).zip(&mut out[step]) {
                    for (sign, step) in steps.iter_mut().enumerate() {
                        let mut coder = Coder {
                            low: 0,
                            range,
                            waiting: 0,
                            out: Vec::new(),
                        };
                        for &(chance, bit) in value {
                            coder.put(chances[chance], bit);
                        }
                        coder.put(EVEN, sign == 1);
                        for &(chance, bit) in rest {
                            coder.put(chances[chance], bit);
                        }
                        debug_assert!(coder.out.is_empty());
                        *step = coder.low << 16
                            | u64::from(coder.waiting) << 8
                            | u64::from(coder.range);
                    }
                }
            }
        }
        Self(out)
    }
}

/// Takes everything that a frame says, once to count it and once to write it.
trait Sink {
    /// Something with a chance that the frame can choose.
    fn say(&mut self, chance: usize, bit: bool);
    /// A part of a value above one, in a group of three chances.
    fn say_large(&mut self, group: usize, part: usize, bit: bool);
    fn say_fixed(&mut self, chance: u8, bit: bool);
    /// All values of a block but the first, none of which is larger than one.
    /// Those have the same chances everywhere, which makes this much faster.
    /// `first` tells whether the first value was not zero.
    fn say_small(&mut self, values: &[i16], first: bool);
    /// A block for which `are_ones` holds, next to some that are filled.
    fn say_ones(&mut self, values: &[i16], neighbours: usize);
}

/// How often every answer occurs.
struct Counts {
    chances: [[u32; 2]; CHANCES],
    large: [[[u32; 2]; 8]; 33],
    /// Blocks of ones, by the number of filled neighbours.
    ones: [u32; 3],
}

impl Counts {
    fn new() -> Self {
        Self {
            chances: [[0; 2]; CHANCES],
            large: [[[0; 2]; 8]; 33],
            ones: [0; 3],
        }
    }

    /// Adds what the blocks of ones say.
    fn settle(mut self) -> Self {
        for (neighbours, times) in std::mem::take(&mut self.ones).into_iter().enumerate() {
            let mut said = Recorder::default();
            said.say_ones(&Ones::BLOCK, neighbours);
            for (chance, bit) in said.values.concat().into_iter().chain(said.rest) {
                self.chances[chance][usize::from(bit)] += times;
            }
        }
        self
    }

    fn plus(mut self, other: &Self) -> Self {
        let own = self.chances.as_flattened_mut().iter_mut();
        let own = own.chain(self.large.as_flattened_mut().as_flattened_mut());
        let others = other.chances.as_flattened().iter();
        let others = others.chain(other.large.as_flattened().as_flattened());
        for (own, other) in own.zip(others) {
            *own += other;
        }
        self
    }

    /// Counts a group of values with the ones next to small values.
    fn move_to_small(&mut self, group: usize) {
        for at in 0..3 {
            let count = std::mem::take(&mut self.chances[VALUES + 3 * group + at]);
            for (sum, count) in self.chances[SMALL + at].iter_mut().zip(count) {
                *sum += count;
            }
        }
        for (part, count) in std::mem::take(&mut self.large[group]).iter().enumerate() {
            for (sum, count) in self.large[SMALL_GROUP][part].iter_mut().zip(count) {
                *sum += count;
            }
        }
    }

    /// The chances that make the frame the smallest.
    fn choose(&self) -> Chances {
        /// What it takes to change a chance, in bits.
        const CHANGE: f64 = 12.0;
        let logs: [f64; 257] = std::array::from_fn(|chance| 8.0 - (chance as f64).log2());
        let bits = |chance: u8, [zeros, ones]: [u32; 2]| {
            let chance = usize::from(chance);
            f64::from(zeros) * logs[chance] + f64::from(ones) * logs[256 - chance]
        };
        let mut out = defaults();
        for (at, chance) in out.iter_mut().enumerate() {
            let count = self.chances[at];
            if count == [0; 2] {
                continue;
            }
            let large = (VALUES..COLOURS)
                .contains(&at)
                .then(|| (at - VALUES) / 3)
                .filter(|_| (at - VALUES) % 3 == 2)
                .map(|group| &self.large[group]);
            let total = |chance: u8| {
                let parts = large.map_or(0.0, |large| {
                    let chances = LARGE[usize::from(chance) - 1];
                    chances.iter().zip(large).map(|(c, n)| bits(*c, *n)).sum()
                });
                bits(chance, count) + parts
            };
            let guess = f64::from(count[0]) / f64::from(count[0] + count[1]) * 256.0;
            let guess = guess as u8;
            let range = match large {
                Some(_) => 1..=255,
                None => guess.max(1)..=guess.saturating_add(1),
            };
            let costs = range.map(|chance| (total(chance), chance));
            if let Some((cost, best)) = costs.min_by(|a, b| a.0.total_cmp(&b.0))
                && cost + CHANGE < total(*chance)
            {
                *chance = best;
            }
        }
        out
    }
}

impl Sink for Counts {
    #[inline(always)]
    fn say(&mut self, chance: usize, bit: bool) {
        self.chances[chance][usize::from(bit)] += 1;
    }

    #[inline(always)]
    fn say_large(&mut self, group: usize, part: usize, bit: bool) {
        self.large[group][part][usize::from(bit)] += 1;
    }

    #[inline(always)]
    fn say_fixed(&mut self, _: u8, _: bool) {}

    #[inline(always)]
    fn say_small(&mut self, values: &[i16], first: bool) {
        let some = values
            .iter()
            .map(|value| u32::from(*value != 0))
            .sum::<u32>();
        let last = values.last().is_some_and(|value| *value != 0);
        self.chances[SMALL][1] += some + u32::from(first) - u32::from(last);
        self.chances[SMALL + 1][0] += values.len() as u32 - some;
        self.chances[SMALL + 1][1] += some;
        self.chances[SMALL + 2][0] += some;
    }

    #[inline(always)]
    fn say_ones(&mut self, _: &[i16], neighbours: usize) {
        self.ones[neighbours] += 1;
    }
}

struct Writer<'a> {
    coder: Coder,
    chances: &'a Chances,
    steps: &'a SmallSteps,
    ones: &'a Ones,
}

impl Sink for Writer<'_> {
    #[inline(always)]
    fn say(&mut self, chance: usize, bit: bool) {
        self.coder.put(self.chances[chance], bit);
    }

    #[inline(always)]
    fn say_large(&mut self, group: usize, part: usize, bit: bool) {
        let chance = self.chances[VALUES + 3 * group + 2];
        self.coder.put(LARGE[usize::from(chance) - 1][part], bit);
    }

    #[inline(always)]
    fn say_fixed(&mut self, chance: u8, bit: bool) {
        self.coder.put(chance, bit);
    }

    #[inline(always)]
    fn say_small(&mut self, values: &[i16], first: bool) {
        self.coder.put_small(self.steps, values, first);
    }

    #[inline(always)]
    fn say_ones(&mut self, values: &[i16], neighbours: usize) {
        self.coder.put_ones(self.ones, values, neighbours);
    }
}

/// The first group of three chances for the value at a place in the order.
const BANDS: [u8; AREA] = {
    let mut out = [27; AREA];
    let mut at = 0;
    while at < 21 {
        out[at] = match at {
            0 => 0,
            1..3 => 3,
            3..6 => 9,
            6..10 => 15,
            _ => 21,
        };
        at += 1;
    }
    out
};

/// The chances of the first group that is for values next to small ones.
const SMALL: usize = VALUES + 3 * SMALL_GROUP;
const SMALL_GROUP: usize = 3;

/// Whether a group is for values next to small ones. The first value of a block
/// has groups of its own, and only counts as a neighbour for the next two.
fn is_small(group: usize) -> bool {
    group >= SMALL_GROUP && (group < 9 || group % 6 == 3 || group % 6 == 4)
}

/// The place of the last value that is not zero.
#[inline(always)]
fn last(values: &[i16]) -> Option<usize> {
    let mut end = values.len();
    // Most blocks end with many zeros, so eight at once.
    while end >= 8
        && values[end - 8..end]
            .iter()
            .fold(0, |all, value| all | value)
            == 0
    {
        end -= 8;
    }
    values[..end].iter().rposition(|&value| value != 0)
}

/// Says the values of a block, which are in the order of `SCAN`.
#[inline(always)]
fn say_values<S: Sink>(sink: &mut S, values: &[i16], ends: Ends, neighbours: usize) {
    if ends == Ends::Early && are_ones(values) {
        sink.say_ones(values, neighbours);
    } else {
        say_each(sink, values, ends, neighbours);
    }
}

/// The same, value by value.
#[inline(always)]
fn say_each<S: Sink>(sink: &mut S, values: &[i16], ends: Ends, neighbours: usize) {
    let last = last(values);
    if ends == Ends::Alike
        && last.is_some()
        && values[1..].iter().all(|value| value.unsigned_abs() <= 1)
    {
        let chance = VALUES + 3 * neighbours;
        sink.say(chance, true);
        let size = u32::from(values[0].unsigned_abs());
        sink.say(chance + 1, size > 0);
        if size > 0 {
            sink.say(chance + 2, size > 1);
            if size > 1 {
                say_large(sink, neighbours, size);
            }
            sink.say_fixed(EVEN, values[0] < 0);
        }
        sink.say_small(&values[1..], size > 0);
        return;
    }
    // Saying where a block ends takes more than some zeros behind it.
    let end = last.map_or(0, |last| if ends == Ends::Early { last + 1 } else { AREA });
    let mut sizes = [0u8; AREA];
    let mut context = neighbours;
    let mut may_end = true;
    for (at, &value) in values[..end].iter().enumerate() {
        let group = usize::from(BANDS[at]) + context;
        let chance = VALUES + 3 * group;
        if may_end {
            sink.say(chance, true);
        }
        may_end = value != 0;
        sink.say(chance + 1, may_end);
        if may_end {
            let size = u32::from(value.unsigned_abs());
            sink.say(chance + 2, size > 1);
            sizes[usize::from(SCAN[at])] = if size > 1 {
                say_large(sink, group, size)
            } else {
                1
            };
            sink.say_fixed(EVEN, value < 0);
        }
        if let Some(near) = NEIGHBOURS.get(at + 1) {
            let [a, b] = near.map(|place| sizes[usize::from(place)]);
            context = usize::from((1 + a + b) >> 1);
        }
    }
    if end < AREA {
        sink.say(VALUES + 3 * (usize::from(BANDS[end]) + context), false);
    }
}

/// Says a size above one; gives the class it counts as for its neighbours.
#[inline(always)]
fn say_large<S: Sink>(sink: &mut S, group: usize, size: u32) -> u8 {
    /// The smallest size of every class, and the chances of the bits that
    /// say which one it is.
    const CLASSES: [(u32, &[u8]); 6] = [
        (5, &[159]),
        (7, &[165, 145]),
        (11, &[173, 148, 140]),
        (19, &[176, 155, 140, 135]),
        (35, &[180, 157, 141, 134, 130]),
        (
            67,
            &[
                254, 254, 254, 252, 249, 243, 230, 196, 177, 153, 140, 133, 130, 129,
            ],
        ),
    ];
    sink.say_large(group, 0, size > 4);
    if size <= 4 {
        sink.say_large(group, 1, size > 2);
        if size > 2 {
            sink.say_large(group, 2, size == 4);
        }
        return size.min(3) as u8;
    }
    let class = match size {
        0..7 => 0,
        7..11 => 1,
        11..19 => 2,
        19..35 => 3,
        35..67 => 4,
        _ => 5,
    };
    sink.say_large(group, 3, class > 1);
    match class {
        0 | 1 => sink.say_large(group, 4, class == 1),
        2 | 3 => {
            sink.say_large(group, 5, false);
            sink.say_large(group, 6, class == 3);
        }
        _ => {
            sink.say_large(group, 5, true);
            sink.say_large(group, 7, class == 5);
        }
    }
    let (from, chances) = CLASSES[class];
    for (shift, &chance) in (0..chances.len()).rev().zip(chances) {
        sink.say_fixed(chance, (size - from) >> shift & 1 == 1);
    }
    if class < 2 { 4 } else { 5 }
}

/// Values to add to a picture.
pub struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    /// What the values are worth, at most `PARTS` possibilities.
    pub qualities: &'a [Quality],
    /// Which of those every block uses; not needed when there is only one.
    pub parts: &'a [u8],
    /// Values per block of 8x8 pixels, in the order of `SCAN`. The rest is
    /// zero, and so is everything in blocks that do not fit in the video.
    pub count: usize,
    pub ends: Ends,
    /// Block by block, including those that only fit partly.
    pub values: &'a [i16],
}

/// Where the values of a block end. Something must say so, unless they go on to
/// the very last one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ends {
    /// After the last one that is not zero.
    Early,
    /// Nowhere, and all places have about the same values.
    Alike,
}

/// What a value is worth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    index: u8,
    /// How much further the average brightness is in its own table.
    average: i8,
}

impl Quality {
    /// The one with steps closest to `step`, in the units of a transform that
    /// keeps the total power.
    pub fn new(step: f32) -> Self {
        let nearest = |steps: &[u16; 256]| {
            (0..=255u8)
                .min_by_key(|&index| {
                    let distance = f32::from(steps[usize::from(index)]) - 8.0 * step;
                    (distance.abs() * 8.0) as u32
                })
                .unwrap_or(0)
        };
        let index = nearest(&STEPS);
        let average = i16::from(nearest(&DC_STEPS)) - i16::from(index);
        Self {
            index,
            average: average.clamp(-15, 15) as i8,
        }
    }

    /// The steps in eighths: of the average, and of all other waves.
    /// Another one for some blocks of the same frame.
    pub fn finer(self, ratio: f32) -> Self {
        let step = f32::from(STEPS[usize::from(self.index)]) / 8.0;
        Self {
            average: self.average,
            ..Self::new(step * ratio)
        }
    }

    pub fn steps(self) -> [i32; 2] {
        let average = i32::from(self.index) + i32::from(self.average);
        [
            i32::from(DC_STEPS[average.clamp(0, 255) as usize]),
            i32::from(STEPS[usize::from(self.index)]),
        ]
    }

    fn write(self, bits: Bits) -> Bits {
        let bits = bits.put(u32::from(self.index), 8);
        let size = u32::from(self.average.unsigned_abs());
        let bits = if size > 0 {
            bits.put(1, 1)
                .put(size, 4)
                .put(u32::from(self.average < 0), 1)
        } else {
            bits.put(0, 1)
        };
        // The colours are like the brightness.
        bits.put(0, 2)
    }
}

/// How a frame is divided in parts that are decoded at the same time.
#[derive(Clone, Copy)]
struct Tiles {
    columns: usize,
    rows: usize,
    /// The number of tiles, and the least and most of them, as powers of two.
    power: u32,
    least: u32,
    most: u32,
}

impl Tiles {
    fn new(width: usize, height: usize) -> Self {
        let columns = width.div_ceil(SIDE);
        let units = columns.div_ceil(UNIT);
        let least = units.div_ceil(64).next_power_of_two().ilog2();
        let most = (units / 4).max(1).ilog2();
        Self {
            columns,
            rows: height.div_ceil(SIDE),
            power: most.clamp(least, 4),
            least,
            most,
        }
    }

    fn count(&self) -> usize {
        1 << self.power
    }

    fn edges(&self, tile: usize) -> (usize, usize) {
        let edge = |tile: usize| {
            let units = self.columns.div_ceil(UNIT);
            (((tile * units) >> self.power) * UNIT).min(self.columns)
        };
        (edge(tile), edge(tile + 1))
    }

    fn write(&self, bits: Bits) -> Bits {
        let more = self.power - self.least;
        let bits = bits.put((1 << more) - 1, more);
        let bits = if self.power < self.most {
            bits.put(0, 1)
        } else {
            bits
        };
        bits.put(0, 1)
    }

    /// Puts all parts of a frame after each other.
    fn join(bits: Bits, settings: &[u8], tiles: &[Vec<u8>]) -> Vec<u8> {
        let mut out = bits.put(settings.len() as u32, 16).bytes;
        out.extend_from_slice(settings);
        for (index, tile) in tiles.iter().enumerate() {
            if index + 1 < tiles.len() {
                out.extend_from_slice(&(tile.len() as u32).to_be_bytes());
            }
            out.extend_from_slice(tile);
        }
        out
    }
}

/// What is known about the blocks above and to the left of the next one.
struct Edges<T> {
    above: Vec<T>,
    left: [T; UNIT],
}

impl<T: Copy + Default> Edges<T> {
    fn new(columns: usize) -> Self {
        Self {
            above: vec![T::default(); columns],
            left: [T::default(); UNIT],
        }
    }

    fn set(&mut self, (row, column): (usize, usize), (wide, high): (usize, usize), value: T) {
        let end = self.above.len().min(column + wide);
        self.above[column..end].fill(value);
        self.left[row % UNIT..][..high].fill(value);
    }

    fn get(&self, row: usize, column: usize) -> (T, T) {
        (self.above[column], self.left[row % UNIT])
    }
}

/// Divides everything in the largest parts that are allowed. `say` gets the
/// place of the chance and the answer; `block` gets the place and the size,
/// both counted in blocks and the size as powers of two. `mixed` tells for a
/// place and a size that a part cannot be that large.
fn divide<T>(
    this: &mut T,
    sizes: fn(&mut T) -> &mut Edges<u8>,
    tiles: &Tiles,
    tile: usize,
    mixed: fn(&T, (usize, usize), usize) -> bool,
    say: fn(&mut T, usize, bool),
    block: fn(&mut T, (usize, usize), (usize, usize)),
) {
    let (from, to) = tiles.edges(tile);
    let mut parts = Vec::new();
    for row in (0..tiles.rows).step_by(UNIT) {
        sizes(this).left = [0; UNIT];
        for column in (from..to).step_by(UNIT) {
            parts.push((row, column, 3));
            while let Some((row, column, size)) = parts.pop() {
                if row >= tiles.rows || column >= tiles.columns {
                    continue;
                }
                let half = (1 << size) >> 1;
                let (above, left) = sizes(this).get(row, column);
                let smaller = |edge: u8| usize::from(edge >> size & 1);
                let chance = 3 * (4 * size + 2 * smaller(left) + smaller(above));
                let below = row + half < tiles.rows;
                let beside = column + half < tiles.columns;
                if size > 0 && mixed(this, (row, column), 1 << size) {
                    let answers = match (below, beside) {
                        (true, true) => 0..3,
                        (false, true) => 1..2,
                        (true, false) => 2..3,
                        (false, false) => 0..0,
                    };
                    for part in answers {
                        say(this, chance + part, true);
                    }
                    for (down, right) in [(half, half), (half, 0), (0, half), (0, 0)] {
                        parts.push((row + down, column + right, size - 1));
                    }
                    continue;
                }
                let (part, wide, high) = match (below, beside) {
                    (true, true) => (0, size, size),
                    (false, true) => (1, size, size - 1),
                    (true, false) => (2, size - 1, size),
                    (false, false) => {
                        for (down, right) in [(half, half), (half, 0), (0, half), (0, 0)] {
                            parts.push((row + down, column + right, size - 1));
                        }
                        continue;
                    }
                };
                say(this, chance + part, false);
                let place = (row, column);
                let edges = sizes(this);
                edges.set(place, (1 << wide, 0), 0xe << wide & 15);
                edges.left[row % UNIT..][..1 << high].fill(0xe << high & 15);
                block(this, place, (wide, high));
            }
        }
    }
}

/// Says one tile of a frame with values.
struct Tile<'a, S> {
    sink: S,
    picture: &'a Picture<'a>,
    tiles: Tiles,
    from: usize,
    to: usize,
    sizes: Edges<u8>,
    skipped: Edges<bool>,
    filled: Edges<bool>,
}

impl<'a, S: Sink> Tile<'a, S> {
    fn say(sink: S, picture: &'a Picture<'a>, tiles: Tiles, tile: usize) -> S {
        let (from, to) = tiles.edges(tile);
        let mut this = Self {
            sink,
            picture,
            tiles,
            from,
            to,
            sizes: Edges::new(tiles.columns),
            skipped: Edges::new(tiles.columns),
            filled: Edges::new(tiles.columns),
        };
        divide(
            &mut this,
            |this| &mut this.sizes,
            &tiles,
            tile,
            Self::is_mixed,
            |this, chance, bit| this.sink.say(SPLIT + chance, bit),
            Self::block,
        );
        this.sink
    }

    /// Whether an area has blocks of different qualities.
    fn is_mixed(&self, (row, column): (usize, usize), size: usize) -> bool {
        let columns = self.tiles.columns;
        let end = columns.min(column + size);
        self.picture.qualities.len() > 1 && {
            let lines = self.picture.parts.chunks_exact(columns);
            let mut area = lines
                .skip(row)
                .take(size)
                .flat_map(|line| &line[column..end]);
            let first = area.next();
            area.any(|part| Some(part) != first)
        }
    }

    fn block(&mut self, (row, column): (usize, usize), (wide, high): (usize, usize)) {
        let place = (row, column);
        let size = (1 << wide, 1 << high);
        if column == self.from && row.is_multiple_of(UNIT) {
            self.skipped.left = [false; UNIT];
            self.filled.left = [false; UNIT];
        }
        let columns = size.0.min(self.tiles.columns - column);
        let rows = size.1.min(self.tiles.rows - row);
        let count = self.picture.count;
        let line = |row: usize| {
            let start = (row * self.tiles.columns + column) * count;
            &self.picture.values[start..start + columns * count]
        };
        let skip = (row..row + rows).all(|row| line(row).iter().all(|&value| value == 0));
        if self.picture.qualities.len() > 1 {
            let part = self.picture.parts[row * self.tiles.columns + column];
            self.sink.say_fixed(255, false);
            self.sink.say(PART, part > 1);
            self.sink
                .say(PART + 1 + usize::from(part > 1), part & 1 == 1);
        }
        let (above, left) = self.skipped.get(row, column);
        let chance = SKIP + usize::from(above) + usize::from(left);
        self.sink.say(chance, skip);
        self.skipped.set(place, size, skip);

        // Everything comes from the same place in the first picture.
        self.sink.say(INTER, true);
        let (above, left) = (row > 0, column > self.from);
        let context = if above || left { 4 } else { 2 };
        self.sink.say(SOURCE + 2 * context, false);
        // The neighbours that count lie next to the middle of a square.
        let middle = match (wide, high) {
            (3, 3) => 3,
            (2, 2) => 1,
            _ => 0,
        };
        let still = usize::from(above && column + middle < self.to)
            + usize::from(left && row + middle < self.tiles.rows);
        self.sink.say(MODE + 3 * (2 - still), false);
        if skip {
            self.filled.set(place, size, false);
            return;
        }
        for row in row..row + rows {
            for (index, values) in line(row).chunks_exact(count).enumerate() {
                let (above, left) = self.filled.get(row, column + index);
                let context = usize::from(above) + usize::from(left);
                say_values(&mut self.sink, values, self.picture.ends, context);
                let filled = values.iter().any(|&value| value != 0);
                self.filled.set((row, column + index), (1, 1), filled);
            }
        }
        // The colours of the smallest blocks, in either direction, come in
        // squares of half the size.
        let (colours, squares) = if wide.min(high) == 0 {
            (SMALL_COLOURS, rows * columns)
        } else {
            (COLOURS, rows.div_ceil(2) * columns.div_ceil(2))
        };
        for _ in 0..2 * squares {
            self.sink.say(colours, false);
        }
    }
}

/// The value that a chance gets by change number `change`.
fn changed(chance: u8, change: usize) -> u8 {
    let near = |distance: i32, from: i32| match distance {
        _ if distance > 2 * from => distance,
        _ if distance % 2 == 1 => from - (distance + 1) / 2,
        _ => from + distance / 2,
    };
    let distance = i32::from(DISTANCES[change]);
    let from = i32::from(chance) - 1;
    let value = if 2 * from <= 255 {
        1 + near(distance, from)
    } else {
        255 - near(distance, 254 - from)
    };
    value as u8
}

fn change(coder: &mut Coder, from: u8, to: u8) {
    let change = (0..DISTANCES.len()).find(|&change| changed(from, change) == to);
    let Some(change) = change.filter(|_| from != to) else {
        coder.put(RARELY, false);
        return;
    };
    coder.put(RARELY, true);
    match change as u32 {
        change @ 0..16 => coder.number(change, 5),
        change @ 16..32 => coder.number(0b10_0000 | (change - 16), 6),
        change @ 32..64 => coder.number(0b1100_0000 | (change - 32), 8),
        change => {
            coder.number(0b111, 3);
            let rest = change - 64;
            if rest < 65 {
                coder.number(rest, 7);
            } else {
                coder.number(rest + 65, 8);
            }
        }
    }
}

/// Everything that a frame says about its chances.
fn settings(chances: &Chances) -> Vec<u8> {
    let defaults = defaults();
    let mut coder = Coder::new();
    // Transforms of 8x8 at most.
    coder.number(1, 2);
    let same = |coder: &mut Coder, count: usize| {
        for _ in 0..count {
            coder.put(RARELY, false);
        }
    };
    let some = |coder: &mut Coder, from: usize, count: usize| {
        for at in from..from + count {
            change(coder, defaults[at], chances[at]);
        }
    };
    // Transforms of 4x4, then those of 8x8: brightness and colours, both first
    // for frames on their own.
    let small = chances[SMALL_COLOURS..PART] != defaults[SMALL_COLOURS..PART];
    coder.put(EVEN, small);
    if small {
        same(&mut coder, 3 * 99);
        some(&mut coder, SMALL_COLOURS, 9);
        same(&mut coder, 90);
    }
    coder.put(EVEN, true);
    same(&mut coder, 99);
    some(&mut coder, VALUES, 99);
    same(&mut coder, 99);
    some(&mut coder, COLOURS, 99);
    some(&mut coder, SKIP, 3);
    some(&mut coder, MODE, 21);
    some(&mut coder, INTER, 4);
    some(&mut coder, SOURCE, 10);
    // Frames on their own.
    same(&mut coder, 36);
    some(&mut coder, SPLIT, 48);
    // Motion.
    same(&mut coder, 3 + 2 * 22 + 2 * 9);
    coder.finish()
}

/// Says which qualities there are.
fn write_parts(bits: Bits, qualities: &[Quality], chances: &Chances) -> Bits {
    if qualities.len() < 2 {
        return bits.put(0, 1);
    }
    // Parts, of which all blocks say the number: the first four of eight.
    let mut bits = bits.put(0b11, 2).put(0b1_1111_1111, 9);
    bits = bits.put(1, 1).put(u32::from(chances[PART]), 8);
    bits = bits.put(0, 1);
    for part in [1, 2] {
        bits = bits.put(1, 1).put(u32::from(chances[PART + part]), 8);
    }
    // Two more for the others, not predicted, and then the qualities.
    bits = bits.put(0, 2).put(0, 1).put(0b11, 2);
    for part in 0..8 {
        bits = match qualities.get(part) {
            Some(quality) => bits.put(1, 1).put(u32::from(quality.index), 8).put(0, 1),
            None => bits.put(0, 1),
        };
        bits = bits.put(0, 3);
    }
    bits
}

/// A frame of the picture in place `HIDDEN` plus the values.
pub fn overlay(picture: &Picture) -> Vec<u8> {
    let tiles = Tiles::new(picture.width, picture.height);
    let mut counts = (0..tiles.count())
        .into_par_iter()
        .map(|tile| Tile::say(Counts::new(), picture, tiles, tile).settle())
        .reduce(Counts::new, |a, b| a.plus(&b));
    let alike = (0..33).filter(|&group| (picture.ends == Ends::Alike) && is_small(group));
    for group in alike.clone().skip(1) {
        counts.move_to_small(group);
    }
    let mut chances = counts.choose();
    for group in alike {
        chances.copy_within(SMALL..SMALL + 3, VALUES + 3 * group);
    }
    let steps = SmallSteps::new([0, 1, 2].map(|at| chances[SMALL + at]));
    let ones = Ones::new(&chances);
    let coded: Vec<Vec<u8>> = (0..tiles.count())
        .into_par_iter()
        .map(|tile| {
            let writer = Writer {
                coder: Coder::new(),
                chances: &chances,
                steps: &steps,
                ones: &ones,
            };
            Tile::say(writer, picture, tiles, tile).coder.finish()
        })
        .collect();
    let mut bits = Bits::default()
        // Not a key frame, shown, error resilient.
        .put(0b1000_0111, 8)
        .put(1 << SHOWN, 8);
    for _ in 0..3 {
        bits = bits.put(HIDDEN, 3).put(0, 1);
    }
    // As large as the hidden picture, ordinary motion, no smoothing.
    bits = bits.put(0b10_0001, 6).put(0, 2).put(0, 10);
    bits = picture.qualities[0].write(bits);
    bits = write_parts(bits, picture.qualities, &chances);
    Tiles::join(tiles.write(bits), &settings(&chances), &coded)
}

/// A hidden key frame of plain grey.
pub fn grey(width: usize, height: usize) -> Vec<u8> {
    struct Plain {
        coder: Coder,
        sizes: Edges<u8>,
        from: usize,
    }
    let mut tiles = Tiles::new(width, height);
    tiles.power = tiles.least;
    let coded: Vec<Vec<u8>> = (0..tiles.count())
        .map(|tile| {
            let mut plain = Plain {
                coder: Coder::new(),
                sizes: Edges::new(tiles.columns),
                from: tiles.edges(tile).0,
            };
            divide(
                &mut plain,
                |plain| &mut plain.sizes,
                &tiles,
                tile,
                |_, _, _| false,
                |plain, chance, bit| plain.coder.put(KEY_SPLITS.as_flattened()[chance], bit),
                |plain, (row, column), _| {
                    let skipped = usize::from(row > 0) + usize::from(column > plain.from);
                    plain.coder.put(SKIPS[skipped], true);
                    // The average of the neighbours, or grey without them.
                    plain.coder.put(137, false);
                    plain.coder.put(144, false);
                },
            );
            plain.coder.finish()
        })
        .collect();
    let mut settings = Coder::new();
    settings.number(0b0100, 4);
    settings.put(RARELY, false);
    settings.put(RARELY, false);
    settings.put(RARELY, false);
    // A key frame, hidden, error resilient, in the usual colours.
    let bits = Bits::default()
        .put(0b1000_0001, 8)
        .put(0x49_8342, 24)
        .put(0b0100, 4)
        .put(width as u32 - 1, 16)
        .put(height as u32 - 1, 16)
        .put(0, 1)
        .put(0, 2)
        .put(0, 10);
    let bits = Quality::new(8.0).write(bits).put(0, 1);
    Tiles::join(tiles.write(bits), &settings.finish(), &coded)
}

/// The level that a decoder needs, ten times.
pub fn level(width: usize, height: usize, fps: u8) -> u8 {
    /// Pixels per picture and per second.
    const LEVELS: [(usize, usize, u8); 14] = [
        (36_864, 829_440, 10),
        (73_728, 2_764_800, 11),
        (122_880, 4_608_000, 20),
        (245_760, 9_216_000, 21),
        (552_960, 20_736_000, 30),
        (983_040, 36_864_000, 31),
        (2_228_224, 83_558_400, 40),
        (2_228_224, 160_432_128, 41),
        (8_912_896, 311_951_360, 50),
        (8_912_896, 588_251_136, 51),
        (8_912_896, 1_176_502_272, 52),
        (35_651_584, 1_176_502_272, 60),
        (35_651_584, 2_353_004_544, 61),
        (35_651_584, 4_706_009_088, 62),
    ];
    let size = width * height;
    LEVELS
        .iter()
        .find(|level| size <= level.0 && size * usize::from(fps) <= level.1)
        .map_or(62, |level| level.2)
}

/// The last picture once more.
pub const AGAIN: [u8; 1] = [0b1000_1000 | SHOWN as u8];

/// Puts frames together of which only the last one is shown.
pub fn bundle(frames: &[&[u8]]) -> Vec<u8> {
    let largest = frames.iter().map(|frame| frame.len()).max().unwrap_or(0);
    let bytes = largest.max(1).ilog2() as usize / 8 + 1;
    let mark = 0xc0 | (bytes as u8 - 1) << 3 | (frames.len() as u8 - 1);
    let mut out = frames.concat();
    out.push(mark);
    for frame in frames {
        out.extend_from_slice(&(frame.len() as u32).to_le_bytes()[..bytes]);
    }
    out.push(mark);
    out
}

/// Reads and copies the start of a frame.
struct Transcript<'a> {
    from: &'a [u8],
    at: usize,
    to: Bits,
}

impl Transcript<'_> {
    fn next(&mut self) -> Option<bool> {
        let bit = self.from.get(self.at / 8)? >> (7 - self.at % 8) & 1 == 1;
        self.at += 1;
        Some(bit)
    }

    fn take(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| {
            let bit = self.next()?;
            self.to.push(bit);
            Some(value << 1 | u32::from(bit))
        })
    }

    /// Something that is only there when the bit in front of it is set.
    fn option(&mut self, count: u32) -> Option<()> {
        if self.take(1)? == 1 {
            self.take(count)?;
        }
        Some(())
    }
}

/// Hides a frame of another encoder and keeps it in place `HIDDEN`. That
/// encoder must make every frame error resilient. `None` for anything that
/// this cannot handle.
pub fn hide(frame: &[u8], width: usize) -> Option<Vec<u8>> {
    let mut copy = Transcript {
        from: frame,
        at: 0,
        to: Bits::default(),
    };
    // Eight bits per value.
    (copy.take(5)? == 0b1_0000).then_some(())?;
    let key = copy.take(1)? == 0;
    copy.next()?.then_some(())?;
    copy.to.push(false);
    (copy.take(1)? == 1).then_some(())?;
    if key {
        (copy.take(24)? == 0x49_8342).then_some(())?;
        copy.take(4)?;
        copy.take(32)?;
        copy.option(32)?;
    } else {
        // Not a frame on its own.
        copy.to.push(false);
        for place in (0..8).rev() {
            let keep = copy.next()?;
            copy.to.push(keep || place == HIDDEN);
        }
        copy.take(12)?;
        // The size of one of the three pictures it builds on.
        let mut same = false;
        for _ in 0..3 {
            same = same || copy.take(1)? == 1;
        }
        if !same {
            copy.take(32)?;
        }
        copy.option(32)?;
        // Precise motion, and the filter for it.
        copy.take(1)?;
        if copy.take(1)? == 0 {
            copy.take(2)?;
        }
    }
    copy.take(2)?;
    // Smoothing.
    copy.take(9)?;
    if copy.take(1)? == 1 && copy.take(1)? == 1 {
        for _ in 0..6 {
            copy.option(7)?;
        }
    }
    copy.take(8)?;
    for _ in 0..3 {
        copy.option(5)?;
    }
    // Parts of the picture with a quality of their own.
    if copy.take(1)? == 1 {
        if copy.take(1)? == 1 {
            for _ in 0..7 {
                copy.option(8)?;
            }
            if copy.take(1)? == 1 {
                for _ in 0..3 {
                    copy.option(8)?;
                }
            }
        }
        if copy.take(1)? == 1 {
            copy.take(1)?;
            for _ in 0..8 {
                copy.option(9)?;
                copy.option(7)?;
                copy.option(2)?;
                copy.option(0)?;
            }
        }
    }
    let tiles = Tiles::new(width, SIDE);
    for _ in tiles.least..tiles.most {
        if copy.take(1)? == 0 {
            break;
        }
    }
    copy.option(1)?;
    copy.take(16)?;
    let rest = frame.get(copy.at.div_ceil(8)..)?;
    let mut out = copy.to.bytes;
    out.extend_from_slice(rest);
    Some(out)
}
