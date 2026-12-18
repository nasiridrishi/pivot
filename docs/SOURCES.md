# Sources

Facts and constants come from these files. No code is copied from any of them.
`scripts/verify_sources.py` compares each cited constant with the pinned file.

## Pinned repositories

- `torvalds/linux` at `4dce97c6c265544342e716e62fd24bbb232590c5` (GPL-2.0 family; each
  file carries its own SPDX tag)
  - `include/linux/rndis.h`: message types, OIDs, status codes, filter bits
  - `include/linux/usb/rndis_host.h`: message layouts
  - `drivers/net/usb/rndis_host.c`, `drivers/net/usb/usbnet.c`: host behaviour
  - `drivers/usb/gadget/function/rndis.c`, `f_rndis.c`: device behaviour
  - `include/uapi/linux/usb/cdc.h`, `include/uapi/linux/usb/ch9.h`: CDC and descriptors
  - `include/uapi/linux/if_ether.h`: MAC address length
- `apple-oss-distributions/xnu` at `f6217f891ac0bb64f3d375211650a4c1ff8ca1ea` (APSL)
  - `bsd/net/if_fake.c`, `bsd/net/if_fake_var.h`, `bsd/net/if.c`, `bsd/net/bpf.c`
- `apple-oss-distributions/configd` at `585b7f2fca293f4642d21d15c5daf187f63c4796` (APSL)
  - `SystemConfiguration.fproj/SCNetworkConfigurationPrivate.h`, `Plugins/IPMonitor/ip_plugin.c`
    (`InterfaceRankGetRankAssertion`, `get_rank_changes`): what each rank does
  - `IPMonitorControl/IPMonitorControlServer.c`, `scutil.tproj/tests.c` (`do_rank`): interface
    ranks need root and end with the process that set them
- `apple-oss-distributions/bootp` at `63cb751ca6a4e148704a701090481fd9a895dda0` (APSL)
  - `IPConfiguration.bproj/ipconfigd.c`: removes a service's rank at each publish
- The installed macOS SDK: `sys/sockio.h`, `net/bpf.h`, `netinet/ip_icmp.h` (echo message
  types), `netinet/in.h` (`IP_BOUND_IF`, through the libc crate)
- RFC 792 (echo message layout and checksum) and RFC 791 (header length field), for the
  monitor's probes
- `jwise/HoRNDIS` at `10ba210bec2ce0538f2a3c126cec3fe2dc33535e` (GPL-2.0-or-later per the
  header of `HoRNDIS.cpp`). Behavioural reference only.

## Microsoft

The MS-RNDIS open specification returns 404 at its former address and is absent from
Microsoft's document listing (checked 2026-11-25). These archived reference pages give
message layouts with byte offsets, under `https://learn.microsoft.com/en-us/previous-versions/`:

| Message | Page |
|---|---|
| PACKET | ff570635(v=vs.85) |
| INITIALIZE, completion | ff570624(v=vs.85), ff570621(v=vs.85) |
| QUERY, completion | ff570641(v=vs.85), ff570638(v=vs.85) |
| SET, completion | ff570654(v=vs.85), ff570651(v=vs.85) |
| RESET, completion | ff570648(v=vs.85), ff570645(v=vs.85) |
| KEEPALIVE, completion | ff570629(v=vs.85), ff570626(v=vs.85) |
| INDICATE_STATUS | ff570617(v=vs.85) |
| HALT | ff570613(v=vs.85) |

No USB-mapping page was found, so USB behaviour is cited to Linux.

The HALT page names the host as sender in its summary and the device in its remarks.
Linux's host sends it on unbind and Linux's gadget accepts it, so here the host sends it.
A comment in the gadget's `rndis.c` gives the USB keepalive interval as 5 seconds.

## Observed on a Galaxy S23 Ultra

| Field | Phone | Linux gadget |
|---|---|---|
| max packets per message | 15 | 1 |
| max transfer size | 23700 | MTU + 80 |
| packet alignment | 2^4 | 2^0 |

HALT: after two HALTs with the packet filter set, the link stopped answering and then stopped
accepting bulk OUT. RESET, KEEPALIVE and re-setting the filter did not revive it; replugging
did. Without HALT, INITIALIZE succeeded on every one of more than 25 consecutive runs, kills
included. The cause is not known, and `clear_halt` on the bulk endpoints timed out when tried
on a link already in that state.

## Observed on macOS 27.2.1

- A `PrimaryRank` set on the service `DHCP-feth0` vanished when the lease was published, while
  the process that had set it was still running.
- A request can also be accepted and leave no IPv4 service (4 of 10 cycles). A stale record of
  an earlier feth with the same name is the suspected cause, unconfirmed. A request that stays shows a service within 0.4 s and a lease within 3 s.
- A new feth interface is unknown to IPConfiguration at first: `ipconfig set` answered
  "interface doesn't exist", then succeeded 215 ms later. configd did not start DHCP on feth
  by itself in 25 s.
- `net.link.fake` defaults gave a bsd-mode pair whose BPF relay carried frames both ways.
- Switching tethering off re-enumerates the phone as `04e8:6860` (MTP and serial) within the
  same second; switching it on brings back `04e8:6863`. No media indication was sent either way.
- Unplugging ends transfers as "cancelled" or "device disconnected". After a replug the RNDIS
  interfaces may appear a couple of seconds after the hotplug event.

