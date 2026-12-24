# How Pivot works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/architecture-dark.svg">
  <img src="images/architecture.svg" alt="Inside your Mac, Pivot.app and the pivot command talk over a local socket to tetherd, which runs as you, drives an Android phone with RNDIS over USB and pings public servers on each connection. It sends requests and frames to tether-helper, the only part that runs as root, which owns the feth pair and sets the interface rank in macOS.">
</picture>

## When the Mac uses the phone

| Choice | Effect |
|---|---|
| `automatic` | Only when nothing macOS ranks higher, such as Ethernet or Wi-Fi, is up |
| `always` | Whenever the phone is connected, ahead of Ethernet and Wi-Fi |
| `never` | Only for what asks for the phone's interface, such as `curl --interface feth0` |

The choice is kept across restarts and can be changed while connected. It sets the rank
of the phone's interface through `scutil --rank`. The rank belongs to a process the helper starts
and ends: macOS drops it with that process, and normal routing returns. With `always`, the Mac stays on the phone even if the phone
itself loses its connection. A VPN can still come first.

## Comparing connections

`tetherd` measures every built-in connection and the phone, each through its own interface, so
nothing is switched to compare them. Every two seconds it sends two echo requests per link: one to
the nearby target, and one to a far target, taking turns:

| Target | What it is | Weight |
|---|---|---|
| Nearby | A public resolver, 8.8.8.8, which answers from wherever is near | 1 |
| US east, US west, Europe | Hosts that Vultr publishes for measuring delay to its regions | 2 each |

A link can be good to a server nearby and poor to another continent, which is why the far
targets count for more. A target that no link reaches is left out, so a server that goes away
cannot favour one link. A link that does better to these does better to nearly every server
on the internet, so there is no setting for a server of your own. A server on a local network,
such as a Tailscale peer at home, is no exception worth one: macOS reaches it through the
interface on that network, whichever link is first. This costs about 6 MB a day on each link.

For each target, a link's cost is the delay that only one reply in twenty exceeds, plus the
mean change between replies, plus 25 ms for each percent lost, over its last 30 replies. An
average would hide a link that keeps spiking. The link's cost is the weighted mean over the
targets. Another link is recommended when it has been better by 30 ms and by 15% for a
minute, or at once when the link in use has not answered for three rounds.

The further ahead the other link is, the shorter that minute gets, down to ten seconds. This
needs the newest 18 replies, about 18 seconds, to agree by at least 150 ms, so that one lost
reply or trouble that is over does not hurry a switch. Time without a lead is taken off again
rather than starting the wait afresh, so a link that fails in bursts is left too. For five
minutes after a switch only a link that is better by three such margins right now is
recommended. In simulation, a link that loses half its replies is left in 18 seconds
(median), and two links that are both good are never switched.

These numbers are Pivot's own
choices.

`pivot switch best`, or the wand in the menu bar app, makes `tetherd` switch to what it
would recommend without being asked; the phone is left out while it is set to `never`.
`pivot switch <interface>` ends that. The menu bar app takes no clicks on a connection until the
wand is turned off. Both put the chosen interface first: the phone through `always` above, Ethernet
or Wi-Fi through a rank the helper holds on `en` plus a unit number, which ends with the helper's
connection like the phone's rank.

### Slow connections

A line whose data allowance has run out can still answer pings quickly. So while Pivot chooses by
itself, it also leaves a connection that carries too little, unless that is turned off in the
settings.

- **It watches first.** Each round reads how much the connection in use has moved, which costs
  nothing. Anything above 5 Mbit/s shows that the line is fine.
- **It downloads only on suspicion.** If less has moved for 20 seconds of the last 30, though
  something was moving, it downloads 64 KB from Cloudflare's speed test, and 128 KB more if that
  came slowly. The clock starts at the first byte, and a slow download is given up after three
  seconds.
- **It leaves** a line below 3 Mbit/s for one that is at least three times as fast, which takes
  64 KB on each of the others to find out.
- **It looks before it moves.** Before a switch for better pings it downloads 64 KB over the other
  connection, unless that was fast enough within the last hour. It does not wait for this when the
  connection in use has stopped answering.
- **It does not go back** to a slow line for its quick answers, unless nothing else works. The
  line is tried with 256 KB after an hour, and then ever less often, down to every six hours.

Looks that find nothing wrong get rarer, from two minutes apart to an hour. Apart from the tries of
a slow line, an idle computer downloads nothing, and one that plays music all day about 2 MB. Cloudflare sees these downloads
as it sees any visit to a website. A line that lets the start of each download through at full
speed can pass for a fast one.

## Menu bar app

`Pivot.app` lists the connections, each as an icon of what it runs over, coloured from green to
red by its delay. A light runs around the one in use, only while the panel is open, and stands
still as a plain ring under macOS's Reduce Motion. The wand above
them, coloured while it is on, lets `tetherd` choose; while it is off, a click on a connection
switches to it. Its settings cover the phone's link and routing choice, opening at login, speed in
the menu bar and notifications. It talks only to `tetherd`, has no rights of its own, and is not
needed for tethering.

A connection that has stopped answering is left out, unless it is the one in use: then it stays,
dimmed, because it is why nothing loads.

A card with the details of a connection opens after the pointer has been on it for half a second.
Its ping, jitter and loss are the ones behind the dots, and "All servers" is the delay behind the
colour. Downloading and Uploading are what the Mac is moving over that connection at the time, and
Link speed is the rate of the cable or the radio. Neither says how fast the internet behind it
is. The card has a window of its own that ignores the pointer, so that it never takes a click
meant for a connection.

The dots rate each connection from 1 to 5 for four uses. The worst of the measurements that
matter to a use decides its rating. A 5 needs all of these, and the steps down to 1 are in
`Activity.swift`:

| Use | Slow replies | Change between replies | Lost |
|---|---|---|---|
| Browsing | 100 ms | any | 1% |
| Gaming | 40 ms | 8 ms | 0.5% |
| Streaming | 200 ms | any | 2% |
| Video calls | 100 ms | 20 ms | 1% |

These limits are Pivot's own choices. The delays are to the nearby target, and the loss is over
the nearby and the far ones. A connection that was found too slow gets a 1 for everything but
gaming, and a red icon. Until then its speed is unknown, so it can rate too high.

## How the privileges are split

- **`tetherd`** runs as you. It opens the phone, runs the RNDIS session and moves frames. It has
  no special rights.
- **`tether-helper`** runs as root and does only what needs root: create and destroy its own
  feth pair, open BPF on the hidden half, start DHCP through `/usr/sbin/ipconfig`, rank the
  link through `/usr/sbin/scutil`, and move frames between BPF and a socket.

`tetherd` talks to the helper over `/var/run/andeth/helper.sock`, which only your account may
open and whose peer the helper checks. Requests are 16 fixed bytes: hello, create, link state,
route, prefer, status, destroy. They carry no strings. The only caller-supplied values are a MAC
address, an MTU, one of three routing choices and the unit number of an `en` interface that
exists, all checked. The helper picks interface names itself and passes `tetherd` one end of a
socket that carries frames. It never passes a BPF descriptor, because a holder could rebind that
to another interface.

The helper removes its interfaces when `tetherd` disconnects or dies, and when it is stopped. A
second helper process covers the first being killed. It deletes only interfaces whose address
matches its own record, or that are the mutual peer of one that does.

## Known limits

- Apple Silicon only. Intel Macs are not supported.
- Tested on one Mac (macOS 27.2.1) with one phone. Never run on macOS 14, the oldest version
  intended.
- IPv4 only: the phone gave no IPv6 address.
- The phone's link dies after a second RNDIS HALT, so Pivot never sends HALT. A link that stops
  answering needs the cable replugged.
- If both helper processes are killed at once, the pair stays until the helper starts again,
  `tether-helper cleanup` runs, or the Mac restarts.
- Speed is measured only on suspicion that a connection is too slow.
- Not tested: reboot, logout, sleep and wake, a failed install undoing itself, and the phone
  sending a media-disconnect message.
- macOS sometimes drops the first DHCP request on a new interface. The helper checks and asks
  again, which costs a second or two.
- macOS can also end DHCP on the phone's interface later, while the link is up. It did so as
  Parallels added a virtual network. The helper checks every five seconds and asks again.
- Logs are not rotated.
- No licence has been chosen.

Copies, allocations and the measured speed are in `HOT_PATH.md`. Where each protocol
constant was verified is in `SOURCES.md`; `scripts/verify_sources.py` checks them.
