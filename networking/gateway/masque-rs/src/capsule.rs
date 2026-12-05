// Minimal RFC 9484 control plane: one unsolicited IPv4 /32 assignment and static TCP routes.
use anyhow::{ensure, Result};
use std::net::Ipv4Addr;

#[derive(Debug, PartialEq)]
pub enum Capsule {
    Address(Ipv4Addr),
    Route(Ipv4Addr),
    Unknown,
}

pub fn configuration(client: Ipv4Addr, targets: &[Ipv4Addr]) -> Vec<u8> {
    let mut bytes = vec![1, 7, 0, 4]; // ADDRESS_ASSIGN: request ID 0, IPv4.
    bytes.extend(client.octets());
    bytes.push(32); // /32 assignment.
    for target in targets {
        bytes.extend([3, 10, 4]); // ROUTE_ADVERTISEMENT: IPv4 host, TCP.
        bytes.extend(target.octets());
        bytes.extend(target.octets());
        bytes.push(6);
    }
    bytes
}

// DATA frames need not align with capsule boundaries.
pub fn decode(buffer: &mut Vec<u8>) -> Result<Vec<Capsule>> {
    let mut capsules = Vec::new();
    loop {
        let mut reader = octets::Octets::with_slice(buffer);
        let (Ok(kind), Ok(length)) = (reader.get_varint(), reader.get_varint()) else {
            break;
        };
        ensure!(length <= 4096, "capsule exceeds PoC limit");
        let end = reader.off() + length as usize;
        if buffer.len() < end {
            break;
        }
        let value = &buffer[reader.off()..end];
        let capsule = match kind {
            1 => {
                ensure!(
                    value.len() == 7 && value[..2] == [0, 4] && value[6] == 32,
                    "expected one unsolicited IPv4 /32 assignment"
                );
                Capsule::Address(Ipv4Addr::new(value[2], value[3], value[4], value[5]))
            }
            3 => {
                ensure!(
                    value.len() == 10
                        && value[0] == 4
                        && value[1..5] == value[5..9]
                        && value[9] == 6,
                    "expected one IPv4 TCP host route"
                );
                Capsule::Route(Ipv4Addr::new(value[1], value[2], value[3], value[4]))
            }
            _ => Capsule::Unknown,
        };
        capsules.push(capsule);
        buffer.drain(..end);
    }
    ensure!(buffer.len() <= 4112, "incomplete capsule exceeds PoC limit");
    Ok(capsules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_capsules_survive_single_byte_reads() {
        let client = Ipv4Addr::new(10, 200, 0, 11);
        let target = Ipv4Addr::new(10, 10, 1, 20);
        let inspect = Ipv4Addr::new(10, 10, 1, 21);
        let wire = [
            1, 7, 0, 4, 10, 200, 0, 11, 32, 3, 10, 4, 10, 10, 1, 20, 10, 10, 1, 20, 6, 3, 10, 4,
            10, 10, 1, 21, 10, 10, 1, 21, 6,
        ];
        assert_eq!(configuration(client, &[target, inspect]), wire);
        let (mut buffer, mut decoded) = (Vec::new(), Vec::new());
        for byte in wire {
            buffer.push(byte);
            decoded.extend(decode(&mut buffer).unwrap());
        }
        assert_eq!(
            decoded,
            [
                Capsule::Address(client),
                Capsule::Route(target),
                Capsule::Route(inspect)
            ]
        );
        assert!(buffer.is_empty());
    }
}
