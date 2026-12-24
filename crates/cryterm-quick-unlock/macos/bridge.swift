// The C interface between Rust and CryptoKit.
//
// Envelope: length of the key reference (2 bytes, big endian), key reference
// (`dataRepresentation`), one-time public key (65 bytes), state of the fingers
// (32 bytes), AES-GCM box, SHA-256 of all of it. CryptoKit ends the whole program
// for some damaged references (`try!` inside the framework), so the hash is
// checked before it sees one.

import CryptoKit
import CryptoTokenKit
import Foundation
import LocalAuthentication
import Security

/// The same as in macos.rs.
private enum Outcome: Int32 {
    case ok = 0
    case cancelled, invalidated, unavailable, notSetUp, failed
}

/// The size of the buffers for the reason of a failure.
private let failureCapacity = 512

private let publicKeyLength = 65

private struct Refusal: Error {
    let outcome: Outcome
}

private struct Envelope {
    let reference: Data
    let oneTime: P256.KeyAgreement.PublicKey
    let fingers: Data
    let box: AES.GCM.SealedBox

    /// Fails unless the bytes are as `seal` has written them.
    init?(_ envelope: Data) {
        let bytes = Data(envelope.dropLast(SHA256.byteCount))
        guard bytes.count > 2, SHA256.hash(data: bytes) == envelope.suffix(SHA256.byteCount)
        else { return nil }
        let referenceEnd = 2 + (Int(bytes[0]) << 8 | Int(bytes[1]))
        let fingersStart = referenceEnd + publicKeyLength
        let boxStart = fingersStart + SHA256.byteCount
        guard bytes.count > boxStart,
            let oneTime = try? P256.KeyAgreement.PublicKey(
                x963Representation: bytes.subdata(in: referenceEnd..<fingersStart)),
            let box = try? AES.GCM.SealedBox(combined: bytes.subdata(in: boxStart..<bytes.count))
        else { return nil }
        reference = bytes.subdata(in: 2..<referenceEnd)
        self.oneTime = oneTime
        fingers = bytes.subdata(in: fingersStart..<boxStart)
        self.box = box
    }
}

/// Which fingers are set up, as a value that changes with them. Shows no dialog.
private func enrolledFingers(_ context: LAContext) throws -> Data {
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
    else { throw error ?? Refusal(outcome: .unavailable) }
    guard let state = context.evaluatedPolicyDomainState
    else { throw Refusal(outcome: .unavailable) }
    return Data(SHA256.hash(data: state))
}

private func wrappingKey(
    _ secret: SharedSecret, _ oneTime: P256.KeyAgreement.PublicKey,
    _ enclave: P256.KeyAgreement.PublicKey
) -> SymmetricKey {
    secret.hkdfDerivedSymmetricKey(
        using: SHA256.self,
        salt: oneTime.x963Representation + enclave.x963Representation,
        sharedInfo: Data("cryterm quick unlock".utf8),
        outputByteCount: 32)
}

/// Loads the key in the Secure Enclave. A reference that names none never will, but
/// any other error may pass.
private func loadKey(
    _ reference: Data, _ context: LAContext
) throws -> SecureEnclave.P256.KeyAgreement.PrivateKey {
    do {
        return try SecureEnclave.P256.KeyAgreement.PrivateKey(
            dataRepresentation: reference, authenticationContext: context)
    } catch let error as NSError
        where error.domain == TKErrorDomain
        && [TKError.Code.corruptedData.rawValue, TKError.Code.badParameter.rawValue]
            .contains(error.code)
    {
        throw Refusal(outcome: .invalidated)
    }
}

/// Looks for the reason also in what has caused the error, because CryptoKit may
/// wrap what comes from the dialog.
private func outcome(of error: Error) -> Outcome {
    if let refusal = error as? Refusal { return refusal.outcome }
    var next: NSError? = error as NSError
    while let error = next {
        if error.domain == LAErrorDomain {
            switch LAError.Code(rawValue: error.code) {
            // The context is invalid once the question is withdrawn.
            case .userCancel, .appCancel, .systemCancel, .userFallback, .invalidContext:
                return .cancelled
            case .biometryNotEnrolled: return .notSetUp
            case .biometryNotAvailable, .biometryLockout, .notInteractive, .passcodeNotSet:
                return .unavailable
            default: return .failed
            }
        }
        if error.domain == NSOSStatusErrorDomain && error.code == Int(errSecUserCanceled) {
            return .cancelled
        }
        next = error.userInfo[NSUnderlyingErrorKey] as? NSError
    }
    return .failed
}

/// Writes only what identifies the error, which is no secret.
private func fail(_ error: Error, _ failure: UnsafeMutablePointer<CChar>) -> Int32 {
    var reasons: [String] = []
    var next: NSError? = error as NSError
    while let error = next {
        reasons.append("\(error.domain) \(error.code)")
        next = error.userInfo[NSUnderlyingErrorKey] as? NSError
    }
    strlcpy(failure, reasons.joined(separator: ", "), failureCapacity)
    return outcome(of: error).rawValue
}

@_cdecl("cryterm_quick_unlock_availability")
public func availability() -> Int32 {
    guard SecureEnclave.isAvailable else { return Outcome.unavailable.rawValue }
    do {
        _ = try enrolledFingers(LAContext())
        return Outcome.ok.rawValue
    } catch { return outcome(of: error).rawValue }
}

/// Makes a key in the Secure Enclave and seals `key` (32 bytes) for it. That takes
/// only its public key, so no dialog appears.
@_cdecl("cryterm_quick_unlock_seal")
public func seal(
    _ key: UnsafePointer<UInt8>, _ envelope: UnsafeMutablePointer<UInt8>, _ capacity: Int,
    _ length: UnsafeMutablePointer<Int>, _ failure: UnsafeMutablePointer<CChar>
) -> Int32 {
    do {
        let fingers = try enrolledFingers(LAContext())
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            [.privateKeyUsage, .biometryCurrentSet], &error)
        else { throw error!.takeRetainedValue() }
        let enclave = try SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: access)
        let oneTime = P256.KeyAgreement.PrivateKey()
        let secret = try oneTime.sharedSecretFromKeyAgreement(with: enclave.publicKey)
        let box = try AES.GCM.seal(
            UnsafeRawBufferPointer(start: key, count: 32),
            using: wrappingKey(secret, oneTime.publicKey, enclave.publicKey))
        let reference = enclave.dataRepresentation
        var result = Data([UInt8(reference.count >> 8), UInt8(reference.count & 0xff)])
        result += reference
        result += oneTime.publicKey.x963Representation
        result += fingers
        result += box.combined!
        result += Data(SHA256.hash(data: result))
        guard result.count <= capacity else { throw Refusal(outcome: .failed) }
        result.copyBytes(to: envelope, count: result.count)
        length.pointee = result.count
        return Outcome.ok.rawValue
    } catch { return fail(error, failure) }
}

/// Makes the `LAContext` of a single question, which `release` has to end.
@_cdecl("cryterm_quick_unlock_question")
public func question() -> UnsafeMutableRawPointer {
    Unmanaged.passRetained(LAContext()).toOpaque()
}

/// Closes the dialog of `open`, also from another thread, or keeps it from appearing.
@_cdecl("cryterm_quick_unlock_withdraw")
public func withdraw(_ question: UnsafeMutableRawPointer) {
    Unmanaged<LAContext>.fromOpaque(question).takeUnretainedValue().invalidate()
}

@_cdecl("cryterm_quick_unlock_release")
public func release(_ question: UnsafeMutableRawPointer) {
    Unmanaged<LAContext>.fromOpaque(question).release()
}

/// Shows the dialog of Touch ID and blocks until the user has answered. Whatever
/// will never work again is refused without it.
@_cdecl("cryterm_quick_unlock_open")
public func open(
    _ question: UnsafeMutableRawPointer, _ envelope: UnsafePointer<UInt8>, _ length: Int,
    _ reason: UnsafePointer<CChar>, _ key: UnsafeMutablePointer<UInt8>,
    _ failure: UnsafeMutablePointer<CChar>
) -> Int32 {
    guard let envelope = Envelope(Data(bytes: envelope, count: length))
    else { return Outcome.invalidated.rawValue }
    do {
        let context = Unmanaged<LAContext>.fromOpaque(question).takeUnretainedValue()
        context.localizedReason = String(cString: reason)
        guard try enrolledFingers(context) == envelope.fingers else {
            throw Refusal(outcome: .invalidated)
        }
        let enclave = try loadKey(envelope.reference, context)
        let secret = try enclave.sharedSecretFromKeyAgreement(with: envelope.oneTime)
        var opened = try AES.GCM.open(
            envelope.box, using: wrappingKey(secret, envelope.oneTime, enclave.publicKey))
        defer { opened.resetBytes(in: 0..<opened.count) }
        guard opened.count == 32 else { throw Refusal(outcome: .invalidated) }
        opened.copyBytes(to: key, count: 32)
        return Outcome.ok.rawValue
    } catch { return fail(error, failure) }
}
