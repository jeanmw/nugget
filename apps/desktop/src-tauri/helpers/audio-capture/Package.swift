// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "discovery-audio-capture",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(
            name: "discovery-audio-capture",
            path: "Sources"
        )
    ]
)
