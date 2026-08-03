import CoreML
import Foundation

final class FdncnnBridge {
    let model: MLModel
    let imageChannels: Int
    let hasSigmaInput: Bool

    init(path: String) throws {
        let configuration = MLModelConfiguration()
        configuration.computeUnits = .cpuAndGPU
        model = try MLModel(
            contentsOf: URL(fileURLWithPath: path),
            configuration: configuration
        )
        imageChannels = model.modelDescription.inputDescriptionsByName["image"]?
            .multiArrayConstraint?.shape.dropFirst().first.flatMap { $0.intValue } ?? 3
        hasSigmaInput = model.modelDescription.inputDescriptionsByName["sigma"] != nil
    }

    func infer(
        input: UnsafePointer<Float>,
        sigma: Float,
        output: UnsafeMutablePointer<Float>
    ) throws {
        let noise = try MLMultiArray(shape: [1, 1, 256, 256], dataType: .float32)
        for index in 0..<(256 * 256) {
            // FDnCNN was trained with noise level normalized to [0, 1]
            // (the export fixture uses 25/255), while the Rust API exposes
            // Lightroom-style percentage units such as sigma=25.
            noise[index] = NSNumber(value: sigma / 255.0)
        }
        if imageChannels == 1 {
            // Qualcomm's MIT-licensed DnCNN checkpoint is grayscale. Run the
            // same residual network independently for each camera channel so
            // it can serve as a small, redistributable fallback model.
            for channel in 0..<3 {
                let image = try MLMultiArray(shape: [1, 1, 256, 256], dataType: .float32)
                for index in 0..<(256 * 256) {
                    image[index] = NSNumber(value: input[channel * 256 * 256 + index])
                }
                let array = try predict(image: image, noise: noise)
                for index in 0..<(256 * 256) {
                    output[channel * 256 * 256 + index] = array[index].floatValue
                }
            }
        } else {
            let image = try MLMultiArray(shape: [1, 3, 256, 256], dataType: .float32)
            for index in 0..<(3 * 256 * 256) {
                image[index] = NSNumber(value: input[index])
            }
            let array = try predict(image: image, noise: noise)
            for index in 0..<(3 * 256 * 256) {
                output[index] = array[index].floatValue
            }
        }
    }

    private func predict(image: MLMultiArray, noise: MLMultiArray) throws -> MLMultiArray {
        var values: [String: MLFeatureValue] = [
            "image": MLFeatureValue(multiArray: image),
        ]
        if hasSigmaInput {
            values["sigma"] = MLFeatureValue(multiArray: noise)
        }
        let features = try MLDictionaryFeatureProvider(dictionary: values)
        let result = try model.prediction(from: features)
        guard let outputName = result.featureNames.first,
              let array = result.featureValue(for: outputName)?.multiArrayValue else {
            throw NSError(domain: "rpe-ai", code: 1)
        }
        return array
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
