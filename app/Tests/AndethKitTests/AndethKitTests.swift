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
    #expect(Request.setCheckSpeed(false).line == "{\"set_check_speed\":false}\n")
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

private func link(
    slowMs: UInt32 = 30, jitterMs: UInt32 = 3, lost: UInt32 = 0, alive: Bool = true
) -> LinkReport {
    LinkReport(
        interface: "en1", primary: false, alive: alive, samples: 150, lost: 30,
        everyday: Everyday(
            typicalUs: slowMs * 1000, slowUs: slowMs * 1000, jitterUs: jitterMs * 1000,
            samples: 120, lost: lost))
}

private func ratings(_ link: LinkReport) -> [Int?] {
    Activity.allCases.map { $0.rating(of: link) }
}

@Test func aGoodConnectionIsGoodForEverything() {
    // The 30 lost in `samples` are on the user's own target, which must not count.
    #expect(ratings(link()) == [5, 5, 5, 5])
}

@Test func aConnectionThatCarriesLittleIsGoodOnlyForGames() {
    var slow = link()
    slow.limitedBps = 300_000
    #expect(ratings(slow) == [1, 5, 1, 1])
}

@Test func eachActivityHasItsOwnNeeds() {
    #expect(ratings(link(slowMs: 150)) == [4, 2, 5, 4])
    #expect(ratings(link(jitterMs: 40)) == [5, 2, 5, 3])
    #expect(ratings(link(lost: 6)) == [3, 2, 3, 3])
}

@Test func theWorstConnectionStillRatesOne() {
    #expect(ratings(link(slowMs: 1000, jitterMs: 500, lost: 60)) == [1, 1, 1, 1])
}

@Test func nothingIsRatedWithoutMeasurements() {
    #expect(ratings(link(alive: false)) == [nil, nil, nil, nil])
    var measuring = link()
    measuring.everyday = nil
    #expect(ratings(measuring) == [nil, nil, nil, nil])
}

/// `reports_have_this_form` in tetherd writes the same text.
@Test func readsWhatTetherdReports() throws {
    let json = """
        {"interface":"en1","primary":false,"alive":true,"samples":10,"lost":0,"median_us":1,
         "slow_us":2,"jitter_us":3,"cost_us":4,
         "everyday":{"typical_us":5,"slow_us":6,"jitter_us":7,"samples":8,"lost":9}}
        """
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    let read = try decoder.decode(LinkReport.self, from: Data(json.utf8))
    #expect(
        read.everyday == Everyday(typicalUs: 5, slowUs: 6, jitterUs: 7, samples: 8, lost: 9))
}

@Test func trafficTakesTwoReadings() {
    var reader = FactsReader(interface: "en0", isPhone: false)
    #expect(reader.traffic(received: 1000, sent: 100, at: 10) == nil)
    #expect(reader.traffic(received: 5000, sent: 300, at: 12) == Speed(down: 2000, up: 100))
    #expect(reader.traffic(received: 0, sent: 0, at: 13) == nil)
}

@Test func anInterfaceThatIsGoneHasNoFacts() {
    var reader = FactsReader(interface: "none0", isPhone: false)
    #expect(reader.read(at: 1) == Facts())
}

@Test func tellsWhatAConnectionRunsOver() {
    #expect(Medium(type: "IEEE80211", name: "Wi-Fi") == .wifi)
    #expect(Medium(type: "Ethernet", name: "Ethernet") == .cable)
    #expect(Medium(type: "Ethernet", name: "iPhone USB") == .phone)
    #expect(Medium(type: nil, name: "en9") == .cable)
}

@Test func listsLinksThatAnswerAndTheOneInUse() {
    var inUse = link()
    inUse.primary = true
    var silentInUse = link(alive: false)
    silentInUse.primary = true
    func shown(_ links: [LinkReport]) -> [LinkReport] {
        Monitor(target: .init(kind: "near", address: "8.8.8.8"), links: links).shown
    }
    #expect(shown([inUse, link(), link(alive: false)]) == [inUse, link()])
    #expect(shown([silentInUse, link()]) == [silentInUse, link()])
    #expect(shown([link(alive: false)]).isEmpty)
}
