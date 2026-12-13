use crate::core::{self, codec, codec::bytes, codec::uint, security};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Channel(Option<([u8; 32], Vec<u8>)>);

impl Channel {
    pub(super) fn reply(
        &mut self,
        command: &str,
        wire: &[u8],
        method: &str,
        response: Value,
    ) -> (Value, Vec<u8>) {
        let fields = codec::decode(wire, 12).unwrap();
        let field = |tag| codec::blob(&fields, tag).unwrap().unwrap();
        assert_eq!(field(1), method.as_bytes());
        let query = matches!(method, "QueryVerifyList" | "QueryVerifyMethod");
        let payload = serde_json::to_vec(&response).unwrap();
        let (clear, reply) = if query {
            assert_eq!(command, security::ESTABLISH);
            let peer = p256::SecretKey::from_slice(&[42; 32]).unwrap();
            let public = p256::PublicKey::from_sec1_bytes(field(2)).unwrap();
            let shared = p256::ecdh::diffie_hellman(peer.to_nonzero_scalar(), public.as_affine());
            let mut key = [0; 32];
            shared
                .extract::<sha2::Sha256>(None)
                .expand(&[], &mut key)
                .unwrap();
            let plain = security::decrypt(&key, field(5)).unwrap();
            let inner = codec::decode(&plain, 8).unwrap();
            assert_eq!(codec::blob(&inner, 3).unwrap(), Some(field(6)));
            let challenge = codec::scalar(&inner, 1).unwrap().unwrap();
            let statement = [
                peer.public_key().to_encoded_point(true).as_bytes(),
                &challenge.to_be_bytes(),
                &123u64.to_be_bytes(),
            ]
            .concat();
            let signature: Signature = SigningKey::from(peer).sign(&statement);
            let reply = [
                bytes(1, signature.to_bytes()),
                uint(2, 123),
                uint(3, core::clock_micros().unwrap() / 1_000_000 + 180),
                bytes(4, payload),
            ]
            .concat();
            self.0 = Some((key, field(6).to_vec()));
            (codec::blob(&inner, 2).unwrap().unwrap().to_vec(), reply)
        } else {
            assert_eq!(command, security::ACCESS);
            let (key, id) = self.0.as_ref().unwrap();
            assert_eq!(field(3), id);
            (security::decrypt(key, field(2)).unwrap(), payload)
        };
        let (key, id) = self.0.as_ref().unwrap();
        let mut body = bytes(
            1,
            security::encrypt(key, &core::random().unwrap(), &reply).unwrap(),
        );
        if !query {
            body.extend(bytes(3, id));
        }
        (serde_json::from_slice(&clear).unwrap(), body)
    }
}
