use crate::EngineElement;
use std::io;
use wot_mercury::mercury::{app::base::element as base, net::bundle::Bundle};

impl EngineElement {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::PingDatacenter(_) => "pingDatacenter",
            Self::AvatarUpdateImplicit(_) => "avatarUpdateImplicit",
            Self::AvatarUpdateExplicit(_) => "avatarUpdateExplicit",
            Self::AckPhysicsCorrection => "ackPhysicsCorrection",
            Self::RequestEntityUpdate(_) => "requestEntityUpdate",
            Self::NrlMsgToCell(_) => "nrlMsgToCell",
            Self::AvatarUpdateWardImplicit(_) => "avatarUpdateWardImplicit",
            Self::AvatarUpdateWardExplicit(_) => "avatarUpdateWardExplicit",
            Self::AckWardPhysicsCorrection(_) => "ackWardPhysicsCorrection",
            Self::RestoreClientAck(_) => "restoreClientAck",
            Self::SendToCell => "sendToCell",
        }
    }

    pub(super) fn fits(&self) -> bool {
        match self {
            Self::RequestEntityUpdate(bytes) | Self::NrlMsgToCell(bytes) => {
                u16::try_from(bytes.len()).is_ok()
            }
            _ => true,
        }
    }

    pub(super) fn write(&self, bundle: &mut Bundle) -> io::Result<()> {
        let mut writer = bundle.element_writer();
        match self {
            Self::PingDatacenter(bytes) => {
                writer.write_simple(base::PingDatacenter { data: *bytes })
            }
            Self::AvatarUpdateImplicit(bytes) => {
                writer.write_simple(base::AvatarUpdateImplicit { data: *bytes })
            }
            Self::AvatarUpdateExplicit(bytes) => {
                writer.write_simple(base::AvatarUpdateExplicit { data: *bytes })
            }
            Self::AckPhysicsCorrection => {
                writer.write_simple(base::AckPhysicsCorrection { data: [] })
            }
            Self::RequestEntityUpdate(bytes) => writer.write_simple(base::RequestEntityUpdate {
                data: bytes.clone(),
            }),
            Self::NrlMsgToCell(bytes) => writer.write_simple(base::NrlMsgToCell {
                data: bytes.clone(),
            }),
            Self::AvatarUpdateWardImplicit(bytes) => {
                writer.write_simple(base::AvatarUpdateWardImplicit { data: *bytes })
            }
            Self::AvatarUpdateWardExplicit(bytes) => {
                writer.write_simple(base::AvatarUpdateWardExplicit { data: *bytes })
            }
            Self::AckWardPhysicsCorrection(bytes) => {
                writer.write_simple(base::AckWardPhysicsCorrection { data: *bytes })
            }
            Self::RestoreClientAck(bytes) => {
                writer.write_simple(base::RestoreClientAck { data: *bytes })
            }
            Self::SendToCell => writer.write_simple(base::SendToCell),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_mercury::mercury::net::bundle::NextElementReader;

    #[test]
    fn engine_elements_use_the_baseapp_lengths_and_ids_without_reinterpreting_the_body() {
        let mut bundle = Bundle::new();
        for element in [
            EngineElement::PingDatacenter([1; 10]),
            EngineElement::AvatarUpdateImplicit([2; 17]),
            EngineElement::AvatarUpdateExplicit([3; 22]),
            EngineElement::AckPhysicsCorrection,
            EngineElement::RequestEntityUpdate(vec![4; 1600]),
            EngineElement::NrlMsgToCell(vec![5; 13]),
            EngineElement::AvatarUpdateWardImplicit([6; 20]),
            EngineElement::AvatarUpdateWardExplicit([7; 29]),
            EngineElement::AckWardPhysicsCorrection([8; 4]),
            EngineElement::RestoreClientAck([9; 4]),
            EngineElement::SendToCell,
        ] {
            assert!(element.fits());
            element.write(&mut bundle).unwrap();
        }
        let mut reader = bundle.element_reader();
        macro_rules! read {
            ($kind:ident, $id:literal) => {{
                let Some(NextElementReader::Element(element)) = reader.next_element() else {
                    panic!("Missing {}", stringify!($kind))
                };
                assert_eq!(element.id(), $id);
                element.read_simple::<base::$kind>().unwrap().element
            }};
        }
        assert_eq!(read!(PingDatacenter, 0x01).data, [1; 10]);
        assert_eq!(read!(AvatarUpdateImplicit, 0x03).data, [2; 17]);
        assert_eq!(read!(AvatarUpdateExplicit, 0x04).data, [3; 22]);
        read!(AckPhysicsCorrection, 0x05);
        assert_eq!(read!(RequestEntityUpdate, 0x06).data, [4; 1600]);
        assert_eq!(read!(NrlMsgToCell, 0x07).data, [5; 13]);
        assert_eq!(read!(AvatarUpdateWardImplicit, 0x08).data, [6; 20]);
        assert_eq!(read!(AvatarUpdateWardExplicit, 0x09).data, [7; 29]);
        assert_eq!(read!(AckWardPhysicsCorrection, 0x0A).data, [8; 4]);
        assert_eq!(read!(RestoreClientAck, 0x0C).data, [9; 4]);
        read!(SendToCell, 0x0F);
        assert!(reader.next_element().is_none());
        assert!(!EngineElement::NrlMsgToCell(vec![0; 65536]).fits());
    }
}
