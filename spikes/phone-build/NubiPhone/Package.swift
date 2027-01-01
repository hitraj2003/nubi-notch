// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "NubiPhone",
    platforms: [
        .iOS("17.5"),
        .macOS(.v14),
    ],
    products: [
        // An xtool project should contain exactly one library product,
        // representing the main app.
        .library(
            name: "NubiPhone",
            targets: ["NubiPhone"]
        ),
    ],
    dependencies: [.package(url: "https://github.com/n0-computer/iroh-ffi", exact: "2.0.0")],
    targets: [
        .target(
            name: "NubiPhone", dependencies: [.product(name: "IrohLib", package: "iroh-ffi")]
        ),
    ]
)
