//! The six palettes of Ava's website (`src/themes/palettes.ts`), each in light and dark.

pub struct Tokens {
    pub bg: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub link: u32,
    pub border: u32,
    pub border_strong: u32,
    pub orb1: u32,
    pub orb2: u32,
    pub orb3: u32,
    pub orb_alpha: f32,
}

pub struct Palette {
    pub name: &'static str,
    pub light: Tokens,
    pub dark: Tokens,
}

macro_rules! t {
    ($bg:expr, $s:expr, $t:expr, $m:expr, $a:expr, $oa:expr, $l:expr, $b:expr, $bs:expr, $o1:expr, $o2:expr, $o3:expr, $al:expr) => {
        Tokens {
            bg: $bg,
            surface: $s,
            text: $t,
            muted: $m,
            accent: $a,
            on_accent: $oa,
            link: $l,
            border: $b,
            border_strong: $bs,
            orb1: $o1,
            orb2: $o2,
            orb3: $o3,
            orb_alpha: $al,
        }
    };
}

pub static PALETTES: [Palette; 6] = [
    Palette {
        name: "Tidepool",
        light: t!(
            0xf2f6f7, 0xffffff, 0x11252c, 0x3a4c55, 0x095c66, 0xffffff, 0x094e57, 0xd3e0e3,
            0x788f96, 0x5fb6b6, 0x86a9db, 0x9ed6c4, 0.2
        ),
        dark: t!(
            0x0d191e, 0x14242b, 0xe2eef0, 0xa8bcc1, 0x5ccaca, 0x0d191e, 0x7fd9d9, 0x22363e,
            0x58737b, 0x1d6e77, 0x2d4d86, 0x24705c, 0.26
        ),
    },
    Palette {
        name: "Fjord",
        light: t!(
            0xf4f6fb, 0xffffff, 0x141b2d, 0x424961, 0x2746ad, 0xffffff, 0x223c95, 0xd8deec,
            0x818ba6, 0x8fb2ff, 0x9ee2cd, 0xbcc6ff, 0.24
        ),
        dark: t!(
            0x0c111f, 0x141b2d, 0xe5e9f5, 0xaab2c9, 0x8eabff, 0x0c111f, 0xa9beff, 0x232c44,
            0x5c688a, 0x2a46a6, 0x1c7865, 0x4a3e9e, 0.25
        ),
    },
    Palette {
        name: "Hearth",
        light: t!(
            0xfbf6ef, 0xfffdf9, 0x2a1c13, 0x584735, 0x844009, 0xffffff, 0x713709, 0xecdfcf,
            0x9e8974, 0xf2b66d, 0xe8957f, 0xf3d58c, 0.21
        ),
        dark: t!(
            0x1b130f, 0x261b15, 0xf3e7dc, 0xc5b1a0, 0xf2a95c, 0x1b130f, 0xf6bf85, 0x3a2a20,
            0x7c6658, 0x8a4a1c, 0x7a3329, 0x8a691d, 0.22
        ),
    },
    Palette {
        name: "Marmalade",
        light: t!(
            0xfff7f2, 0xffffff, 0x2a1617, 0x604444, 0x922c23, 0xffffff, 0x7f261e, 0xf1ddd5,
            0xa58681, 0xffb48c, 0xf59cb2, 0xffd47d, 0.23
        ),
        dark: t!(
            0x1d1112, 0x29191a, 0xf7e6e3, 0xccaeaa, 0xff8e76, 0x1d1112, 0xffab99, 0x3e2627,
            0x816364, 0x8e2f2a, 0x7b2d52, 0x8a5914, 0.27
        ),
    },
    Palette {
        name: "Plum & Brass",
        light: t!(
            0xf7f3f7, 0xffffff, 0x24152a, 0x56435e, 0x76298a, 0xffffff, 0x6a247c, 0xe6dbe8,
            0x97859e, 0xc99bd9, 0xe2b871, 0xa9a1e1, 0.2
        ),
        dark: t!(
            0x140d19, 0x1f1527, 0xede3f1, 0xbcaac5, 0xd79eec, 0x140d19, 0xe2b6f2, 0x32243d,
            0x736280, 0x5b2370, 0x7a5a1d, 0x3a2f7a, 0.27
        ),
    },
    Palette {
        name: "Midnight Emerald",
        light: t!(
            0xf2f6f4, 0xffffff, 0x0f2019, 0x3a4e46, 0x0a6042, 0xffffff, 0x095238, 0xd5e2dc,
            0x7a9086, 0x7ccaa6, 0x90a9e0, 0xcdb77c, 0.2
        ),
        dark: t!(
            0x09130f, 0x101f1a, 0xdfefe7, 0x9eb9ad, 0x4fd49f, 0x09130f, 0x7fe2bb, 0x1c3129,
            0x517063, 0x135c43, 0x1d3570, 0x5c4a16, 0.36
        ),
    },
];
