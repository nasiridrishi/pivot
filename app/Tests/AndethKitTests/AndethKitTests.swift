import Foundation
import Testing

@testable import AndethKit

private func status(_ state: String = "connected", links: Int = 1, rx: Int = 0, tx: Int = 0)
    -> Status
{
    let json = """
        {"state":"\(state)","since":1795623987,"interface":"feth0","host_mac":"02:00:00:00:00:01",
         "mtu":1500,"device":{"rndis_version":[1,0],"max_packets_per_message":15,
         "max_transfer_size":23700,"packet_alignment_bytes":16},"media_up":true,"links":\(links),
         "last_error":null,"counters":{"rx_frames":1,"rx_bytes":\(rx),"rx_errors":0,"tx_frames":1,
         "tx_bytes":\(tx),"tx_transfers":1,"tx_dropped":0},"version":"0.1.0",
         "settings":{"routing":"always","auto_connect":true},"routing":"automatic",
         "routing_error":null}
        """
    return try! Status.decode(Data(json.utf8))
}

@Test func readsAStatus() {
    let s = status()
    #expect(s.state == .connected)
    #expect(s.interface == "feth0")
    #expect(s.settings == Settings(routing: .always, autoConnect: true))
    #expect(s.routing == .automatic)
}

/// `requests_have_these_forms` in tetherd checks the same texts.
@Test func requestsHaveTheseForms() {
    #expect(Request.status.line == "\"status\"\n")
    #expect(Request.connect.line == "\"connect\"\n")
    #expect(Request.disconnect.line == "\"disconnect\"\n")
    #expect(Request.setRouting(.always).line == "{\"set_routing\":\"always\"}\n")
    #expect(Request.setAutoConnect(false).line == "{\"set_auto_connect\":false}\n")
    #expect(Request.setAutoSwitch(true).line == "{\"set_auto_switch\":true}\n")
    #expect(Request.setImportantHost(nil).line == "{\"set_important_host\":null}\n")
    #expect(
        Request.setImportantHost("vpn.example.com\"}").line
            == "{\"set_important_host\":\"vpn.example.com\"}\n")
}

@Test func aMissingDaemonIsNotRunning() {
    #expect(throws: ClientError.notRunning) {
        try Client(path: "/tmp/andeth-no-such-socket").send(.status)
    }
}

@Test func anOverlongPathIsRefused() {
    #expect(throws: ClientError.system(ENAMETOOLONG)) {
        try Client(path: "/" + String(repeating: "x", count: 200)).send(.status)
    }
}

@Test func speedIsTheChangePerSecond() {
    var meter = Meter()
    #expect(meter.speed(of: status(rx: 1000, tx: 100), at: 10) == .zero)
    #expect(meter.speed(of: status(rx: 5000, tx: 300), at: 12) == Speed(down: 2000, up: 100))
}

@Test func aNewLinkStartsOver() {
    var meter = Meter()
    _ = meter.speed(of: status(rx: 1000), at: 1)
    #expect(meter.speed(of: status(links: 2, rx: 9000), at: 2) == .zero)
    #expect(meter.speed(of: status("waiting"), at: 3) == .zero)
    #expect(meter.speed(of: status(links: 2, rx: 9999), at: 4) == .zero)
}

@Test func speedsAreReadable() {
    #expect(Format.speed(0) == "0 kbit/s")
    #expect(Format.speed(25_000) == "200 kbit/s")
    #expect(Format.speed(3_300_000) == "26.4 Mbit/s")
    #expect(Format.speed(50_000_000) == "400 Mbit/s")
}

@Test func tidiesAProductName() {
    #expect(Network.tidy(product: "SAMSUNG_Android") == "Samsung Android")
    #expect(Network.tidy(product: "Pixel 8") == "Pixel 8")
    #expect(Network.tidy(product: "USB_Modem") == "USB Modem")
}
