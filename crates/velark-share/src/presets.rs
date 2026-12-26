//! Games whose usual ports are certain.

pub struct Preset {
    pub name: &'static str,
    pub tcp: &'static [u16],
    pub udp: &'static [u16],
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        name: "Minecraft Java",
        tcp: &[25565],
        udp: &[],
    },
    Preset {
        name: "Factorio",
        tcp: &[],
        udp: &[34197],
    },
    Preset {
        name: "Terraria",
        tcp: &[7777],
        udp: &[],
    },
    Preset {
        name: "Valheim",
        tcp: &[],
        udp: &[2456, 2457],
    },
];
