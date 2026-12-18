// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "andeth",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "AndethKit"),
        .target(name: "AndethUI", dependencies: ["AndethKit"]),
        .executableTarget(name: "Andeth", dependencies: ["AndethUI"]),
        .testTarget(name: "AndethKitTests", dependencies: ["AndethKit"]),
    ]
)
