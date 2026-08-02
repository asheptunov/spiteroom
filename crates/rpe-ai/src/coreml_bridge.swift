import CoreML
import Foundation

final class FdncnnBridge {
    let model: MLModel

    init(path: String) throws {
        let configuration = MLModelConfiguration()
        configuration.computeUnits = .cpuAndGPU
        model = try MLModel(
            contentsOf: URL(fileURLWithPath: path),
            configuration: configuration
        )
    }

    func infer(
        input: UnsafePointer<Float>,
        sigma: Float,
        output: UnsafeMutablePointer<Float>
    ) throws {
        let image = try MLMultiArray(shape: [1, 3, 256, 256], dataType: .float32)
        let noise = try MLMultiArray(shape: [1, 1, 256, 256], dataType: .float32)
        for index in 0..<(3 * 256 * 256) {
            image[index] = NSNumber(value: input[index])
        }
        for index in 0..<(256 * 256) {
            // FDnCNN was trained with noise level normalized to [0, 1]
            // (the export fixture uses 25/255), while the Rust API exposes
            // Lightroom-style percentage units such as sigma=25.
            noise[index] = NSNumber(value: sigma / 255.0)
        }
        let features = try MLDictionaryFeatureProvider(dictionary: [
            "image": MLFeatureValue(multiArray: image),
            "sigma": MLFeatureValue(multiArray: noise),
        ])
        let result = try model.prediction(from: features)
        guard let outputName = result.featureNames.first,
              let array = result.featureValue(for: outputName)?.multiArrayValue else {
            throw NSError(domain: "rpe-ai", code: 1)
        }
        for index in 0..<(3 * 256 * 256) {
            output[index] = array[index].floatValue
        }
    }
}

@_cdecl("rpe_fdncnn_create")
public func rpe_fdncnn_create(_ path: UnsafePointer<CChar>) -> UnsafeMutableRawPointer? {
    do {
        return Unmanaged.passRetained(
            try FdncnnBridge(path: String(cString: path))
        ).toOpaque()
    } catch {
        return nil
    }
}

@_cdecl("rpe_fdncnn_destroy")
public func rpe_fdncnn_destroy(_ pointer: UnsafeMutableRawPointer) {
    Unmanaged<FdncnnBridge>.fromOpaque(pointer).release()
}

@_cdecl("rpe_fdncnn_infer")
public func rpe_fdncnn_infer(
    _ pointer: UnsafeMutableRawPointer,
    _ input: UnsafePointer<Float>,
    _ sigma: Float,
    _ output: UnsafeMutablePointer<Float>
) -> Int32 {
    do {
        try Unmanaged<FdncnnBridge>.fromOpaque(pointer)
            .takeUnretainedValue()
            .infer(input: input, sigma: sigma, output: output)
        return 0
    } catch {
        return -1
    }
}
