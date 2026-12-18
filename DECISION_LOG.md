# Decision log

### 2026-12-18 Minimal design for the Pivot panel
- **Decision:** Which layout and interaction model to propose for the menu bar panel, which the owner finds has too much text.
- **Options:** A, a list like the macOS Wi-Fi menu where a click on a row switches. B, one large line for the link in use with the others below. C, a list with a small delay graph per link. D, the current list with sections removed and explicit Use buttons.
- **Advisor:** D with status in the menu bar icon and rows that are not clickable; medium confidence. Main concerns: the panel refreshes every second, so a row that appears can move a click target under the pointer and stall RDP for seconds; a quality dot would need thresholds the daemon does not send and could contradict the recommendation.
- **Final call:** Showed the owner versions 1 (D), 2 (A) and 3 (B), recommending 1. C is dropped. The owner chooses.
- **Reason:** C needs a protocol addition and redraws three graphs every two seconds. The click-target risk was checked in `Model.poll` and `Panel.swift`.
