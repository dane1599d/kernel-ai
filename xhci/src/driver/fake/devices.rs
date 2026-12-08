//! The fake controller's USB devices: keyboards, mice, USB 2 hubs, with the
//! ports and requests a hub has (USB 2.0 11.24), and mass storage sticks.

use super::stick::{BULK_IN, BULK_OUT, Stick};
use crate::regs::speed;
use std::boxed::Box;
use std::vec;
use std::vec::Vec;

/// What a fake device is.
#[derive(Clone)]
pub enum Kind {
    Keyboard,
    Mouse,
    /// A USB 2 hub, with what is on each of its ports.
    Hub(Vec<Option<Device>>),
    /// A Bulk-Only mass storage stick.
    Stick(Box<Stick>),
}

/// One fake device, and the hub port state that goes with it when it sits on one.
#[derive(Clone)]
pub struct Device {
    pub kind: Kind,
    pub speed: u8,
    /// A SuperSpeed hub: its bcdUSB says 3.0.
    pub super_speed: bool,
    /// Resets of its port never finish.
    pub stuck: bool,
    /// A stick's bulk endpoints describe this max packet size, not the
    /// speed's.
    pub stick_packet: Option<u16>,
    /// SET_CONFIGURATION stalls.
    pub refuses_configuration: bool,
    /// Its configuration repeats its HID interface twice more, at the same
    /// interrupt IN (0x81) and at 0x80, as a broken device's might.
    pub doubled: bool,
    /// On its hub's port; false once unplugged from it, when the port keeps
    /// its connect change for the hub to report.
    present: bool,
    pub(super) powered: bool,
    pub(super) enabled: bool,
    pub(super) change: u16,
    /// For a hub: its own wHubChange (local power, over-current).
    hub_change: u16,
}

impl Device {
    fn new(kind: Kind, speed: u8) -> Self {
        Self {
            kind,
            speed,
            super_speed: false,
            stuck: false,
            stick_packet: None,
            refuses_configuration: false,
            doubled: false,
            present: true,
            powered: false,
            enabled: false,
            change: 0,
            hub_change: 0,
        }
    }

    pub fn keyboard() -> Self {
        Self::new(Kind::Keyboard, speed::FULL)
    }

    pub fn mouse() -> Self {
        Self::new(Kind::Mouse, speed::LOW)
    }

    /// A high-speed hub.
    pub fn hub(ports: Vec<Option<Device>>) -> Self {
        Self::new(Kind::Hub(ports), speed::HIGH)
    }

    /// A full-speed hub.
    pub fn slow_hub(ports: Vec<Option<Device>>) -> Self {
        Self::new(Kind::Hub(ports), speed::FULL)
    }

    /// A stick of `blocks` 512-byte blocks at `speed`; SuperSpeed and up
    /// describe a burst for each bulk endpoint.
    pub fn stick(speed: u8, blocks: usize) -> Self {
        let mut stick = Self::new(Kind::Stick(Box::new(Stick::new(blocks))), speed);
        stick.super_speed = speed >= speed::SUPER;
        stick
    }

    pub fn stick_mut(&mut self) -> Option<&mut Stick> {
        match &mut self.kind {
            Kind::Stick(stick) => Some(stick),
            _ => None,
        }
    }

    /// Whether the request never finishes (a stick's Bulk-Only reset, when
    /// scripted to hang).
    pub(super) fn hangs(&mut self, setup: [u8; 8]) -> bool {
        let reset = setup[0] == 0x21 && setup[1] == 0xFF;
        reset && self.stick_mut().is_some_and(|stick| stick.reset_hangs)
    }

    pub fn super_hub(ports: Vec<Option<Device>>) -> Self {
        let mut hub = Self::new(Kind::Hub(ports), speed::SUPER);
        hub.super_speed = true;
        hub
    }

    fn descriptor(&self) -> [u8; 18] {
        let class = matches!(self.kind, Kind::Hub(_)).then_some(9).unwrap_or(0);
        let usb = if self.super_speed { 0x0300u16 } else { 0x0200 };
        let [u0, u1] = usb.to_le_bytes();
        let packet = if self.super_speed { 9 } else { 64 };
        [
            18, 1, u0, u1, class, 0, 0, packet, 0x27, 0x06, 0x01, 0x00, 0, 1, 0, 0, 0, 1,
        ]
    }

    /// A stick's configuration: one Bulk-Only interface, its bulk IN and OUT
    /// endpoints at the speed's packet size, each with a companion giving a
    /// burst at SuperSpeed.
    fn stick_configuration(&self) -> Vec<u8> {
        let packet: u16 = self.stick_packet.unwrap_or(match self.speed {
            speed::FULL | speed::LOW => 64,
            speed::HIGH => 512,
            _ => 1024,
        });
        let [p0, p1] = packet.to_le_bytes();
        let mut bytes = vec![9, 2, 0, 0, 1, 1, 0, 0x80, 50];
        bytes.extend([9, 4, 0, 0, 2, 8, 6, 0x50, 0]);
        for (address, burst) in [(BULK_IN, 3), (BULK_OUT, 1)] {
            bytes.extend([7, 5, address, 2, p0, p1, 0]);
            if self.super_speed {
                bytes.extend([6, 0x30, burst, 0, 0, 0]);
            }
        }
        let total = bytes.len() as u16;
        bytes[2..4].copy_from_slice(&total.to_le_bytes());
        bytes
    }

    fn configuration(&self) -> Vec<u8> {
        let (class, subclass, protocol, extra): (u8, u8, u8, &[u8]) = match self.kind {
            Kind::Keyboard => (3, 1, 1, &[9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0]),
            Kind::Mouse => (3, 1, 2, &[9, 0x21, 0x11, 1, 0, 1, 0x22, 0, 0]),
            Kind::Hub(_) => (9, 0, 0, &[]),
            Kind::Stick(_) => return self.stick_configuration(),
        };
        let mut bytes = vec![9, 2, 0, 0, 1, 1, 0, 0xA0, 50];
        let endpoints: &[u8] = if self.doubled {
            &[0x81, 0x81, 0x80]
        } else {
            &[0x81]
        };
        for (number, &endpoint) in endpoints.iter().enumerate() {
            bytes.extend([9, 4, number as u8, 0, 1, class, subclass, protocol, 0]);
            bytes.extend(extra);
            bytes.extend([7, 5, endpoint, 3, 8, 0, 10]);
        }
        bytes[4] = endpoints.len() as u8;
        let total = bytes.len() as u16;
        bytes[2..4].copy_from_slice(&total.to_le_bytes());
        bytes
    }

    /// The device at the end of `route` below this one (a hub's ports, the
    /// lowest nibble first).
    pub(super) fn at(&mut self, route: u32) -> Option<&mut Device> {
        if route == 0 {
            return Some(self);
        }
        let Kind::Hub(ports) = &mut self.kind else {
            return None;
        };
        let port = (route & 0xF) as usize;
        let behind = ports.get_mut(port.checked_sub(1)?)?.as_mut()?;
        // Nothing is reached through a port that is not powered and enabled.
        if !(behind.present && behind.powered && behind.enabled) {
            return None;
        }
        behind.at(route >> 4)
    }

    /// A control request to this device; None is a stall.
    pub(super) fn control(&mut self, setup: [u8; 8]) -> Option<Vec<u8>> {
        let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let index = usize::from(u16::from_le_bytes([setup[4], setup[5]]));
        let mut answer = match (setup[0], setup[1]) {
            (0x80, 6) => match (value >> 8) as u8 {
                1 => self.descriptor().to_vec(),
                2 => self.configuration(),
                _ => return None,
            },
            (0x00, 9) if self.refuses_configuration => return None,
            (0x00, 9) | (0x21, 0x0A) | (0x21, 0x0B) => Vec::new(),
            // A stick's Bulk-Only reset, Get Max LUN, and an endpoint's halt
            // cleared, on its interface 0.
            (0x21, 0xFF) if index == 0 => {
                self.stick_mut()?.reset();
                Vec::new()
            }
            (0xA1, 0xFE) if index == 0 => {
                let stick = self.stick_mut()?;
                if stick.max_lun_stalls {
                    return None;
                }
                vec![stick.max_lun]
            }
            (0x02, 1) if value == 0 => {
                self.stick_mut()?.clear_halt(index as u8);
                Vec::new()
            }
            (0xA0, 0) if matches!(self.kind, Kind::Hub(_)) => {
                let [c0, c1] = self.hub_change.to_le_bytes();
                vec![0, 0, c0, c1]
            }
            (0x20, 1) if matches!(self.kind, Kind::Hub(_)) && value < 2 => {
                self.hub_change &= !(1 << value);
                Vec::new()
            }
            (0xA0, 6) => {
                let Kind::Hub(ports) = &self.kind else {
                    return None;
                };
                // As QEMU's hub sends it: characteristics 0x000a (a think time of
                // 8 bit times), 2 ms to power good, and a bLength of 7 plus the
                // two masks, which is 10 for 8 ports and more.
                let masks = (ports.len() + 1).div_ceil(8);
                let mut bytes = vec![0, 0x29, ports.len() as u8, 0x0A, 0, 1, 0];
                bytes.extend(vec![0xFF; 2 * masks]);
                bytes[0] = bytes.len() as u8;
                bytes
            }
            (0xA3, 0) => {
                let port = self.port(index)?;
                let mut status = 0u16;
                let Some(device) = port.as_ref().filter(|d| d.powered) else {
                    return Some(vec![0x00, 0x01, 0, 0]);
                };
                if !device.present {
                    // Powered, nothing connected; the change stays to be read.
                    let [c0, c1] = device.change.to_le_bytes();
                    return Some(vec![0x00, 0x01, c0, c1]);
                }
                status |= 1 | (1 << 8);
                status |= u16::from(device.enabled) << 1;
                status |= u16::from(device.speed == speed::LOW) << 9;
                status |= u16::from(device.speed == speed::HIGH) << 10;
                let [s0, s1] = status.to_le_bytes();
                let [c0, c1] = device.change.to_le_bytes();
                vec![s0, s1, c0, c1]
            }
            (0x23, 3) => {
                if let Some(Some(device)) = self.port(index) {
                    match value {
                        8 => {
                            device.powered = true;
                            device.change |= 1;
                        }
                        4 if device.present && device.powered && !device.stuck => {
                            device.enabled = true;
                            device.change |= 1 << 4;
                        }
                        _ => {}
                    }
                } else if self.port(index).is_none() {
                    return None;
                }
                Vec::new()
            }
            (0x23, 1) => {
                if let Some(Some(device)) = self.port(index) {
                    // C_PORT_CONNECTION (16) up to C_PORT_RESET (20).
                    if (16..=20).contains(&value) {
                        device.change &= !(1 << (value - 16));
                    }
                } else if self.port(index).is_none() {
                    return None;
                }
                Vec::new()
            }
            _ => return None,
        };
        answer.truncate(length);
        Some(answer)
    }

    /// Takes the device off this hub's port `number`: the port shows nothing
    /// connected, with its connect change set.
    pub fn unplug_port(&mut self, number: usize) {
        if let Some(Some(device)) = self.port(number) {
            device.present = false;
            device.enabled = false;
            device.change |= 1;
        }
    }

    /// Puts `device` on this hub's powered port `number`, connected but not
    /// enabled until reset, with its connect change set.
    pub fn plug_port(&mut self, number: usize, mut device: Device) {
        device.powered = true;
        device.change |= 1;
        if let Some(port) = self.port(number) {
            *port = Some(device);
        }
    }

    /// A change on this hub's port `number` that leaves what is on it
    /// connected and enabled, such as C_PORT_SUSPEND (`1 << 2`).
    pub fn port_event(&mut self, number: usize, change: u16) {
        if let Some(Some(device)) = self.port(number) {
            device.change |= change;
        }
    }

    /// A change of the hub's own (wHubChange bits: 1 local power, 2
    /// over-current), which its status-change bitmap reports as bit 0.
    pub fn hub_event(&mut self, change: u16) {
        self.hub_change |= change;
    }

    pub fn hub_change(&self) -> u16 {
        self.hub_change
    }

    /// The hub's status-change bitmap (USB 2.0 11.12.4): bit 0 for a change
    /// of its own, bit N for port N with a change not cleared.
    pub fn changes(&self) -> Vec<u8> {
        let Kind::Hub(ports) = &self.kind else {
            return Vec::new();
        };
        let mut bitmap = vec![0u8; (ports.len() + 1).div_ceil(8)];
        bitmap[0] |= u8::from(self.hub_change != 0);
        for (at, port) in ports.iter().enumerate() {
            if port.as_ref().is_some_and(|d| d.change != 0) {
                bitmap[(at + 1) / 8] |= 1 << ((at + 1) % 8);
            }
        }
        bitmap
    }

    /// Port `number` (1-based) of a hub: None when this is no hub or has no such
    /// port, Some of its device, if one is on it.
    fn port(&mut self, number: usize) -> Option<&mut Option<Device>> {
        let Kind::Hub(ports) = &mut self.kind else {
            return None;
        };
        ports.get_mut(number.checked_sub(1)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_reached_through_a_port_that_is_not_powered_and_enabled() {
        let mut hub = Device::hub(vec![Some(Device::keyboard())]);
        assert!(hub.at(1).is_none(), "an unpowered port");
        let Kind::Hub(ports) = &mut hub.kind else {
            unreachable!()
        };
        let behind = ports[0].as_mut().unwrap();
        behind.powered = true;
        assert!(hub.at(1).is_none(), "a port not reset yet");
        let Kind::Hub(ports) = &mut hub.kind else {
            unreachable!()
        };
        ports[0].as_mut().unwrap().enabled = true;
        assert!(hub.at(1).is_some());
        assert!(hub.at(2).is_none(), "no such port");
    }
}
