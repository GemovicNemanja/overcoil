// swift-tools-version: 6.0
// The macOS shell over the application core: the generated bindings in `OvercoilCore`, the
// views in `OvercoilShell`, and tests that run with no app on screen. `scripts/macos-bindings.sh`
// produces the XCFramework and the `OvercoilCore` sources before this package resolves.
import PackageDescription

let package = Package(
    name: "OvercoilShell",
    platforms: [.macOS(.v15)],
    products: [
        .library(name: "OvercoilShell", targets: ["OvercoilShell"]),
    ],
    targets: [
        // The app crate as a static library with its C header, built by the bindings script.
        .binaryTarget(name: "OvercoilCoreFFI", path: "OvercoilCoreFFI.xcframework"),
        // The generated Swift over that library. The frameworks are what the static library's
        // macOS adapter calls: the Security framework for the peer's code signature,
        // LocalAuthentication for the presence dialog and ServiceManagement for the runtime
        // helper's login item.
        .target(
            name: "OvercoilCore",
            dependencies: ["OvercoilCoreFFI"],
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("LocalAuthentication"),
                .linkedFramework("ServiceManagement"),
                .linkedLibrary("iconv"),
            ]
        ),
        .target(name: "OvercoilShell", dependencies: ["OvercoilCore"]),
        .testTarget(name: "OvercoilShellTests", dependencies: ["OvercoilShell"]),
        .testTarget(name: "OvercoilShellSnapshots", dependencies: ["OvercoilShell"]),
    ],
    swiftLanguageModes: [.v5]
)
