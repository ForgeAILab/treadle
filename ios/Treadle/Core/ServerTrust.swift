import CryptoKit
import Foundation
import Security

enum SPKIPin {
    static func sha256(certificate: SecCertificate) -> String? {
        sha256(der: SecCertificateCopyData(certificate) as Data)
    }
    static func sha256(der: Data) -> String? {
        let bytes = [UInt8](der)
        guard let certificate = element(bytes, at: 0, end: bytes.count), certificate.tag == 0x30,
              certificate.full.upperBound == bytes.count,
              let tbs = element(bytes, at: certificate.body.lowerBound, end: certificate.body.upperBound), tbs.tag == 0x30 else { return nil }
        var offset = tbs.body.lowerBound
        if bytes[offset] == 0xa0 {
            guard let version = element(bytes, at: offset, end: tbs.body.upperBound) else { return nil }
            offset = version.full.upperBound
        }
        // TBSCertificate: serial, signature, issuer, validity, subject, then SubjectPublicKeyInfo.
        for _ in 0..<5 {
            guard let field = element(bytes, at: offset, end: tbs.body.upperBound) else { return nil }
            offset = field.full.upperBound
        }
        guard let spki = element(bytes, at: offset, end: tbs.body.upperBound), spki.tag == 0x30 else { return nil }
        return Data(SHA256.hash(data: Data(bytes[spki.full]))).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
    private static func element(_ bytes: [UInt8], at start: Int, end: Int) -> (tag: UInt8, body: Range<Int>, full: Range<Int>)? {
        guard start + 2 <= end else { return nil }
        var offset = start + 2
        var length = Int(bytes[start + 1])
        if length >= 128 {
            let count = length & 0x7f
            guard (1...4).contains(count), offset + count <= end, bytes[offset] != 0 else { return nil }
            length = 0
            for byte in bytes[offset..<(offset + count)] { length = (length << 8) | Int(byte) }
            guard length >= 128 else { return nil }
            offset += count
        }
        guard length > 0, length <= end - offset else { return nil }
        return (bytes[start], offset..<(offset + length), start..<(offset + length))
    }
}

final class PinnedSessionDelegate: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    let identity: RemoteIdentity
    private let lock = NSLock()
    private var recordedFailure: CoreError?
    var failure: CoreError? { lock.withLock { recordedFailure } }
    init(identity: RemoteIdentity) { self.identity = identity }
    private func fail(_ error: CoreError) {
        lock.withLock { if recordedFailure != .identityChanged { recordedFailure = error } }
    }
    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        authorize(challenge, completionHandler: completionHandler)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        authorize(challenge, completionHandler: completionHandler)
    }
    private func authorize(_ challenge: URLAuthenticationChallenge,
                           completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        let space = challenge.protectionSpace
        let origin = URLComponents(string: identity.origin.value)!
        guard failure == nil, space.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              space.host == origin.host, space.port == origin.port,
              let trust = space.serverTrust, let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first,
              SPKIPin.sha256(certificate: leaf) == identity.tlsSpkiSha256 else {
            fail(.identityChanged)
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        // The QR authenticates this key. System trust, certificate dates and hostname policies do not.
        completionHandler(.useCredential, URLCredential(trust: trust))
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        fail(.invalidResponse)
        completionHandler(nil)
    }
}
