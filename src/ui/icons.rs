macro_rules! include_icon {
    ($name:ident, $filename:expr) => {
        pub const $name: egui::ImageSource<'static> =
            egui::include_image!(concat!("../../assets/ui/icons/", $filename));
    };
}

macro_rules! include_icons {
    ($($constant:ident => $name:literal),* $(,)?) => {
        $(
            include_icon!($constant, concat!($name, ".png"));
        )*


        pub fn from_name(name: &str) -> egui::ImageSource<'static> {
            match name {
                $(
                    $name => $constant,
                )*
                _ => UNKNOWN,
            }
        }

    };
}

include_icons! [
    BACKFILL => "backfill",
    BATTERY => "battery",
    CATEGORY_DOORS_VENTS => "category_doors_vents",
    CATEGORY_FAUNA => "category_fauna",
    CATEGORY_KEYS => "category_keys",
    CATEGORY_SPAWNS_EXITS => "category_spawns_exits",
    CATEGORY_UESC => "category_uesc",
    CLAYMORE => "claymore",
    CONVEYANCE_REQUEST => "conveyance_request",
    CRYO_CLEARANCE_KEY => "cryo_clearance_key",
    CRYO_COOLANT => "cryo_coolant",
    DOOR => "door",
    DOOR_LOCKED => "door_locked",
    EXFIL => "exfil",
    FELINI => "felini",
    FUSE => "fuse",
    GOAL => "goal",
    INFIL => "infil",
    LIGHT => "light",
    LOCK => "lock",
    OUTPOST_KEY_1 => "outpost_key_1",
    OUTPOST_KEY_2 => "outpost_key_2",
    OUTPOST_KEY_3 => "outpost_key_3",
    PANEL => "panel",
    PROXIMITY_DRONE => "proximity_drone",
    RADAR => "radar",
    SCAN_TERMINAL => "scan_terminal",
    SECURITY_CLEARANCE_MONITOR => "security_clearance_monitor",
    SKRAC => "skrac",
    TICK => "tick",
    TREASURE_CHEST => "treasure_chest",
    UESC_SHIP => "uesc_ship",
    UESC_TELEPORTER => "uesc_teleporter",
    VENT => "vent",

    UNKNOWN => "unknown",
];
