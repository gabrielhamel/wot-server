/// Identifiers of the model parts rendered from a native Vehicle.publicInfo.compDescr.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VehicleAppearance {
    pub nation: u8,
    pub type_id: u16,
    pub chassis: u16,
    pub turret: u16,
    pub gun: u16,
}

impl VehicleAppearance {
    pub fn from_descriptor(descriptor: &[u8]) -> Option<Self> {
        let (&header, body) = descriptor.split_first()?;
        let nation = header >> 4;
        crate::NATIONS.get(usize::from(nation))?;
        let (type_id, modules) = match header & 0x0f {
            1 => {
                let (&id, modules) = body.split_first()?;
                (u16::from(id), modules)
            }
            3 => {
                let (id, modules) = body.split_first_chunk::<2>()?;
                (u16::from_le_bytes(*id), modules)
            }
            _ => return None,
        };
        let [
            chassis_lo,
            chassis_hi,
            _,
            _,
            _,
            _,
            _,
            _,
            turret_lo,
            turret_hi,
            gun_lo,
            gun_hi,
            _flags,
            ..,
        ] = *modules
        else {
            return None;
        };
        Some(Self {
            nation,
            type_id,
            chassis: u16::from_le_bytes([chassis_lo, chassis_hi]),
            turret: u16::from_le_bytes([turret_lo, turret_hi]),
            gun: u16::from_le_bytes([gun_lo, gun_hi]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn public_appearance_depends_only_on_rendered_parts() {
        let observer = Actor::named("Observer").who_can(VehicleAppearance::from_descriptor);
        let expected = VehicleAppearance {
            nation: 1,
            type_id: 17,
            chassis: 259,
            turret: 773,
            gun: 1031,
        };
        let plain = [0x11, 17, 3, 1, 4, 0, 5, 0, 6, 0, 5, 3, 7, 4, 0];
        let fitted = [
            0x11, 17, 3, 1, 87, 2, 89, 6, 91, 9, 5, 3, 7, 4, 3, 42, 0, 53, 0,
        ];
        assert_eq!(observer.reads(&plain), Some(expected));
        assert_eq!(observer.reads(&fitted), Some(expected));
        let extended = [0x13, 17, 2, 3, 1, 4, 0, 5, 0, 6, 0, 5, 3, 7, 4, 0];
        assert_eq!(
            observer.reads(&extended),
            Some(VehicleAppearance {
                type_id: 529,
                ..expected
            })
        );
        for length in 0..plain.len() {
            assert!(observer.reads(&plain[..length]).is_none());
        }
        let mut wrong = plain;
        for header in [0x12, 0xf1] {
            wrong[0] = header;
            assert!(observer.reads(&wrong).is_none());
        }
    }
}
