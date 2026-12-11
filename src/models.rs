use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamBrand {
    VGen,
    Crucial,
    Kingston,
    Corsair,
    GSkill,
}

impl RamBrand {
    pub const ALL: [RamBrand; 5] = [
        RamBrand::VGen,
        RamBrand::Crucial,
        RamBrand::Kingston,
        RamBrand::Corsair,
        RamBrand::GSkill,
    ];

    pub fn from_cli_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "v-gen" | "vgen" => Some(RamBrand::VGen),
            "crucial" => Some(RamBrand::Crucial),
            "kingston" => Some(RamBrand::Kingston),
            "corsair" => Some(RamBrand::Corsair),
            "g.skill" | "gskill" => Some(RamBrand::GSkill),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            RamBrand::VGen => "V-GeN",
            RamBrand::Crucial => "Crucial",
            RamBrand::Kingston => "Kingston",
            RamBrand::Corsair => "Corsair",
            RamBrand::GSkill => "G.SKILL",
        }
    }

    pub fn series_name(&self) -> &'static str {
        match self {
            RamBrand::VGen => "V-GeN Rescue",
            RamBrand::Crucial => "Crucial Pro",
            RamBrand::Kingston => "Kingston FURY",
            RamBrand::Corsair => "Corsair Vengeance",
            RamBrand::GSkill => "G.SKILL Trident Z",
        }
    }

    pub fn manufacturer(&self) -> &'static str {
        match self {
            RamBrand::VGen => "V-GeN Indonesia",
            RamBrand::Crucial => "Crucial Technology",
            RamBrand::Kingston => "Kingston",
            RamBrand::Corsair => "Corsair",
            RamBrand::GSkill => "G.SKILL International",
        }
    }

    pub fn multiplier_pct(&self) -> u64 {
        match self {
            RamBrand::VGen => 85,
            RamBrand::Crucial => 95,
            RamBrand::Kingston => 100,
            RamBrand::Corsair => 115,
            RamBrand::GSkill => 130,
        }
    }

    pub fn part_number(&self, ddr: &str, gb: u64, speed_mts: u32) -> String {
        let ddr_num = match ddr {
            "DDR3" => "3",
            "DDR4" => "4",
            _ => "5",
        };
        match self {
            RamBrand::VGen => format!("VGN-D{ddr_num}-{gb}G-{speed_mts}"),
            RamBrand::Crucial => format!("CT{gb}G{speed_mts}S{ddr_num}"),
            RamBrand::Kingston => format!("KF{ddr_num}{speed_mts}C32BB-{gb}"),
            RamBrand::Corsair => format!("CMK{gb}GX{ddr_num}M1B{speed_mts}"),
            RamBrand::GSkill => format!("F{ddr_num}-{speed_mts}J3036-{gb}G"),
        }
    }
}

impl fmt::Display for RamBrand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DdrGeneration {
    Ddr3,
    Ddr4,
    Ddr5,
}

impl DdrGeneration {
    pub const ALL: [DdrGeneration; 3] = [
        DdrGeneration::Ddr3,
        DdrGeneration::Ddr4,
        DdrGeneration::Ddr5,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            DdrGeneration::Ddr3 => "DDR3",
            DdrGeneration::Ddr4 => "DDR4",
            DdrGeneration::Ddr5 => "DDR5",
        }
    }

    pub fn speeds(&self) -> &'static [SpeedOption] {
        match self {
            DdrGeneration::Ddr3 => &[
                SpeedOption {
                    mts: 1333,
                    label: "1333 MT/s",
                    multiplier_pct: 100,
                },
                SpeedOption {
                    mts: 1600,
                    label: "1600 MT/s",
                    multiplier_pct: 115,
                },
                SpeedOption {
                    mts: 1866,
                    label: "1866 MT/s",
                    multiplier_pct: 135,
                },
                SpeedOption {
                    mts: 2133,
                    label: "2133 MT/s",
                    multiplier_pct: 160,
                },
            ],
            DdrGeneration::Ddr4 => &[
                SpeedOption {
                    mts: 2400,
                    label: "2400 MT/s",
                    multiplier_pct: 100,
                },
                SpeedOption {
                    mts: 2666,
                    label: "2666 MT/s",
                    multiplier_pct: 112,
                },
                SpeedOption {
                    mts: 3200,
                    label: "3200 MT/s",
                    multiplier_pct: 130,
                },
                SpeedOption {
                    mts: 3600,
                    label: "3600 MT/s",
                    multiplier_pct: 155,
                },
            ],
            DdrGeneration::Ddr5 => &[
                SpeedOption {
                    mts: 4800,
                    label: "4800 MT/s",
                    multiplier_pct: 100,
                },
                SpeedOption {
                    mts: 5600,
                    label: "5600 MT/s",
                    multiplier_pct: 118,
                },
                SpeedOption {
                    mts: 6400,
                    label: "6400 MT/s",
                    multiplier_pct: 140,
                },
                SpeedOption {
                    mts: 8000,
                    label: "8000 MT/s (OC)",
                    multiplier_pct: 185,
                },
            ],
        }
    }

    fn base_price_per_8gb(&self) -> u64 {
        match self {
            DdrGeneration::Ddr3 => 320_000,
            DdrGeneration::Ddr4 => 390_000,
            DdrGeneration::Ddr5 => 850_000,
        }
    }

    pub fn timing_profile(&self) -> &'static str {
        match self {
            DdrGeneration::Ddr3 => "CL9-9-9-24 @ 1.50V",
            DdrGeneration::Ddr4 => "CL16-18-18-38 @ 1.35V (XMP 2.0)",
            DdrGeneration::Ddr5 => "CL30-36-36-76 @ 1.40V (EXPO / XMP 3.0)",
        }
    }
}

impl fmt::Display for DdrGeneration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedOption {
    pub mts: u32,
    pub label: &'static str,
    pub multiplier_pct: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityOption {
    pub gb: u64,
    pub label: &'static str,
    pub multiplier_tenths: u64, // e.g., 19 => 1.9x
}

pub const CAPACITIES: [CapacityOption; 5] = [
    CapacityOption {
        gb: 8,
        label: "+8 GB",
        multiplier_tenths: 10,
    },
    CapacityOption {
        gb: 16,
        label: "+16 GB",
        multiplier_tenths: 19,
    },
    CapacityOption {
        gb: 32,
        label: "+32 GB",
        multiplier_tenths: 36,
    },
    CapacityOption {
        gb: 64,
        label: "+64 GB",
        multiplier_tenths: 68,
    },
    CapacityOption {
        gb: 128,
        label: "+128 GB",
        multiplier_tenths: 125,
    },
];

#[derive(Debug, Clone, Copy)]
pub struct RamPackage {
    pub brand: RamBrand,
    pub ddr: DdrGeneration,
    pub speed: SpeedOption,
    pub capacity: CapacityOption,
}

pub const DISCOUNT_PCT: u64 = 40;

impl RamPackage {
    /// Calculates realistic Indonesian market price (pre-discount), rounded to nearest Rp 1.000.
    pub fn market_price_idr(&self) -> u64 {
        let base = self.ddr.base_price_per_8gb();
        let raw = base
            * self.brand.multiplier_pct()
            * self.speed.multiplier_pct
            * self.capacity.multiplier_tenths
            / 100_000;
        ((raw + 500) / 1000) * 1000
    }

    /// Calculates final price after 40% discount, rounded to nearest Rp 1.000.
    pub fn price_idr(&self) -> u64 {
        let discounted = self.market_price_idr() * (100 - DISCOUNT_PCT) / 100;
        ((discounted + 500) / 1000) * 1000
    }

    pub fn part_number(&self) -> String {
        self.brand
            .part_number(self.ddr.as_str(), self.capacity.gb, self.speed.mts)
    }
}

/// Format an integer Rupiah amount as e.g. `Rp 1.250.000`.
pub fn format_idr(amount: u64) -> String {
    let digits = amount.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            formatted.push('.');
        }
        formatted.push(ch);
    }
    let rev: String = formatted.chars().rev().collect();
    format!("Rp {rev}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_idr() {
        assert_eq!(format_idr(0), "Rp 0");
        assert_eq!(format_idr(500), "Rp 500");
        assert_eq!(format_idr(120_000), "Rp 120.000");
        assert_eq!(format_idr(1_620_000), "Rp 1.620.000");
        assert_eq!(format_idr(10_406_000), "Rp 10.406.000");
    }

    #[test]
    fn test_price_scales_by_brand_and_specs() {
        let vgen = RamPackage {
            brand: RamBrand::VGen,
            ddr: DdrGeneration::Ddr5,
            speed: DdrGeneration::Ddr5.speeds()[0],
            capacity: CAPACITIES[0],
        };
        let kingston = RamPackage {
            brand: RamBrand::Kingston,
            ..vgen
        };
        let gskill = RamPackage {
            brand: RamBrand::GSkill,
            ..vgen
        };
        assert_eq!(kingston.market_price_idr(), 850_000);
        assert_eq!(kingston.price_idr(), 510_000); // 40% off 850.000
        assert!(vgen.price_idr() < kingston.price_idr());
        assert!(gskill.price_idr() > kingston.price_idr());
        assert_eq!(gskill.price_idr() % 1000, 0);
    }
}
