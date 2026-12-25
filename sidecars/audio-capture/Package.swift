// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "knote-audio-capture",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "knote-audio-capture", targets: ["AudioCapture"]),
        .library(name: "AudioCaptureCore", targets: ["AudioCaptureCore"]),
    ],
    targets: [
        .target(
            name: "AudioCaptureCore",
            linkerSettings: [
                .linkedFramework("AVFoundation"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("AudioToolbox"),
            ]
        ),
        .executableTarget(
            name: "AudioCapture",
            dependencies: ["AudioCaptureCore"]
        ),
        .testTarget(
            name: "AudioCaptureTests",
            dependencies: ["AudioCaptureCore"]
        ),
    ]
)
