Control messages captured from a Galaxy S23 Ultra (04e8:6863) with
`tether probe --exercise --capture`. The address in `mac_complete.bin` is replaced with
`02:00:00:00:00:01`. Everything else is as captured.

`set_filter_*.bin` and `bulk_*.bin` come from `tether sniff --capture`. In the bulk transfers
the source address is replaced with `02:00:00:00:00:02` and everything after each Ethernet
header is zeroed. RNDIS headers and lengths are as captured.
