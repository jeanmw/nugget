// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "nugget-audio-capture",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(
            name: "nugget-audio-capture",
            path: "Sources"
        )
    ]
)
