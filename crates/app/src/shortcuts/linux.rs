use super::{Event, Input, Key, Modifiers, Sender, receive};
use anyhow::{Result, ensure};
use skyhand_perception::linux::connect;
use x11rb::{
    connection::Connection,
    protocol::{
        Event as XEvent,
        xinput::{ConnectionExt as _, EventMask, KeyEventFlags, XIEventMask},
        xproto::{ConnectionExt as _, KeyButMask as Mask},
    },
};

pub(super) fn run(ready: &mut impl FnMut(), tx: &Sender<Event>) -> Result<()> {
    let (conn, screen) = connect()?;
    let setup = conn.setup();
    let root = setup.roots[screen].root;
    let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
    ensure!(
        (version.major_version, version.minor_version) >= (2, 2),
        "XInput 2.2 required"
    );
    let devices = conn.xinput_xi_query_device(0_u16)?.reply()?.infos;
    let xtest: Vec<_> = devices
        .into_iter()
        .filter(|device| device.name.windows(5).any(|name| name == b"XTEST"))
        .map(|device| device.deviceid)
        .collect();
    ensure!(!xtest.is_empty(), "Cannot identify injected input");
    let map = conn
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?
        .reply()?;
    ensure!(map.keysyms_per_keycode > 0, "No keyboard layout");
    let keys: Vec<_> = map
        .keysyms
        .chunks_exact(map.keysyms_per_keycode.into())
        .map(|codes| match codes[0] {
            0xff1b => Key::Escape,
            0x20 => Key::Space,
            0x68 => Key::H,
            0x6a => Key::J,
            _ => Key::Other,
        })
        .collect();
    conn.xinput_xi_select_events(
        root,
        &[EventMask {
            deviceid: 1, // all master devices
            mask: vec![XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE],
        }],
    )?
    .check()?;
    ready();
    while !tx.is_closed() {
        let (event, down) = match conn.wait_for_event()? {
            XEvent::XinputRawKeyPress(e) => (e, true),
            XEvent::XinputRawKeyRelease(e) => (e, false),
            // Read the key map again on layout changes.
            XEvent::MappingNotify(_) => return Ok(()),
            _ => continue,
        };
        let key = event
            .detail
            .checked_sub(setup.min_keycode.into())
            .and_then(|index| keys.get(index as usize))
            .copied()
            .unwrap_or(Key::Other);
        let modifiers = if !down || key == Key::Other {
            Modifiers::Other
        } else {
            let chord = Mask::CONTROL | Mask::SHIFT;
            let mask = conn.query_pointer(root)?.reply()?.mask
                & (chord | Mask::MOD1 | Mask::MOD4 | Mask::MOD5);
            if u16::from(mask) == 0 {
                Modifiers::None
            } else if mask == chord {
                Modifiers::ControlShift
            } else {
                Modifiers::Other
            }
        };
        receive(Input {
            key,
            modifiers,
            down,
            repeat: event.flags.contains(KeyEventFlags::KEY_REPEAT),
            injected: event.response_type & 0x80 != 0 || xtest.contains(&event.sourceid),
        });
    }
    Ok(())
}
