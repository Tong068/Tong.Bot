use crate::core::{
    self, Error, Result, check,
    codec::{self, bytes, uint},
    security,
};
use p256::{
    PublicKey, SecretKey,
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
    elliptic_curve::sec1::ToEncodedPoint,
};
use sha2::Sha256;
use zeroize::Zeroizing;

const SLOT: &str = "83c562376e929cbaa587870fbb72d8c7f3cfe9771df14808eb30aa917923fdd5ce";
const SERVER: &str = "03ffd43b6cb68597b090277521d9cce396d2c24df439889ec09aac3552ba1851d8";
const INVALID: Error = Error {
    code: "LOGIN_SMS_RESPONSE_INVALID",
};

pub(super) struct Channel {
    peer: PublicKey,
    public: p256::EncodedPoint,
    key: Zeroizing<[u8; 32]>,
    id: Zeroizing<[u8; 32]>,
    challenge: u64,
    expires: Option<u64>,
    replies: Vec<[u8; 12]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Query,
    QueryMethod,
    CheckType,
    VerifyUin,
    Get,
    Check,
}

impl Operation {
    pub(super) fn establishes(self) -> bool {
        matches!(self, Self::Query | Self::QueryMethod)
    }

    pub(super) fn request(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Query => ("query_verify_list", security::ESTABLISH, "QueryVerifyList"),
            Self::QueryMethod => (
                "query_verify_method",
                security::ESTABLISH,
                "QueryVerifyMethod",
            ),
            Self::CheckType => ("check_verify_type", security::ACCESS, "CheckVerifyType"),
            Self::VerifyUin => ("submit_verify_uin", security::ACCESS, "SubmitVerifyUin"),
            Self::Get => ("get_security_sms", security::ACCESS, "GetSMS"),
            Self::Check => ("check_security_sms", security::ACCESS, "CheckSMS"),
        }
    }
}

impl Channel {
    pub(super) fn new() -> Result<Self> {
        let peer =
            PublicKey::from_sec1_bytes(&hex::decode(SERVER).unwrap()).map_err(|_| INVALID)?;
        #[cfg(test)]
        let peer = {
            assert_eq!(
                peer.to_encoded_point(true).as_bytes(),
                &hex::decode(SERVER).unwrap()
            );
            SecretKey::from_slice(&[42; 32]).unwrap().public_key()
        };
        let secret =
            SecretKey::from_slice(&*Zeroizing::new(core::random::<32>()?)).map_err(|_| INVALID)?;
        let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
        let mut key = Zeroizing::new([0; 32]);
        shared
            .extract::<Sha256>(None)
            .expand(&[], &mut *key)
            .map_err(|_| INVALID)?;
        Ok(Self {
            peer,
            public: secret.public_key().to_encoded_point(true),
            key,
            id: Zeroizing::new(core::random()?),
            challenge: u64::from_le_bytes(core::random()?),
            expires: None,
            replies: Vec::new(),
        })
    }

    pub(super) fn encode(&self, operation: Operation, data: &[u8]) -> Result<Vec<u8>> {
        check(
            !data.is_empty() && data.len() <= 16384,
            "LOGIN_CHALLENGE_INVALID",
        )?;
        let method = bytes(1, operation.request().2);
        let nonce = core::random()?;
        if operation.establishes() {
            check(self.expires.is_none(), "LOGIN_CHALLENGE_MISMATCH")?;
            let mut inner = Zeroizing::new(uint(1, self.challenge));
            inner.extend(bytes(2, data));
            inner.extend(bytes(3, self.id.as_slice()));
            Ok([
                method,
                bytes(2, self.public.as_bytes()),
                bytes(4, SLOT),
                bytes(5, security::encrypt(&self.key, &nonce, &inner)?),
                bytes(6, self.id.as_slice()),
            ]
            .concat())
        } else {
            let now = core::clock_micros()? / 1_000_000;
            check(
                self.expires.is_some_and(|expires| now < expires),
                "LOGIN_CHALLENGE_EXPIRED",
            )?;
            Ok([
                method,
                bytes(2, security::encrypt(&self.key, &nonce, data)?),
                bytes(3, self.id.as_slice()),
            ]
            .concat())
        }
    }

    pub(super) fn decode(
        &mut self,
        operation: Operation,
        wire: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        let query = operation.establishes();
        check(query == self.expires.is_none(), INVALID.code)?;
        if let Some(expires) = self.expires {
            check(
                core::clock_micros()? / 1_000_000 < expires,
                "LOGIN_CHALLENGE_EXPIRED",
            )?;
        }
        let fields = security::strict_fields(
            wire,
            if query {
                &[(1, 2), (2, 0)]
            } else {
                &[(1, 2), (2, 0), (3, 2)]
            },
        )?;
        check(
            codec::scalar(&fields, 2)?.unwrap_or(0) == 0,
            "LOGIN_SMS_REFUSED",
        )?;
        if !query {
            check(
                codec::blob(&fields, 3)? == Some(self.id.as_slice()),
                INVALID.code,
            )?;
        }
        let envelope = codec::blob(&fields, 1)?.ok_or(INVALID)?;
        let plain = Zeroizing::new(security::decrypt(&self.key, envelope).map_err(|_| INVALID)?);
        let nonce = envelope[..12].try_into().unwrap();
        check(!self.replies.contains(&nonce), INVALID.code)?;
        if !query {
            self.replies.push(nonce);
            return Ok(plain);
        }
        let inner = security::strict_fields(&plain, &[(1, 2), (2, 0), (3, 0), (4, 2), (5, 2)])?;
        let signature =
            Signature::from_slice(codec::blob(&inner, 1)?.ok_or(INVALID)?).map_err(|_| INVALID)?;
        let statement = [
            self.peer.to_encoded_point(true).as_bytes(),
            &self.challenge.to_be_bytes(),
            &codec::scalar(&inner, 2)?.unwrap_or(0).to_be_bytes(),
        ]
        .concat();
        VerifyingKey::from(self.peer)
            .verify(&statement, &signature)
            .map_err(|_| INVALID)?;
        let expires = codec::scalar(&inner, 3)?.ok_or(INVALID)?;
        check(
            expires > core::clock_micros()? / 1_000_000,
            "LOGIN_CHALLENGE_EXPIRED",
        )?;
        let data = codec::blob(&inner, 4)?.ok_or(INVALID)?;
        self.expires = Some(expires);
        self.replies.push(nonce);
        Ok(Zeroizing::new(data.to_vec()))
    }

    pub(super) fn expires_at(&self) -> Option<u64> {
        self.expires.map(|seconds| seconds.saturating_mul(1000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forged_handshake_does_not_activate_the_channel() {
        let mut channel = Channel::new().unwrap();
        let invalid = [
            bytes(1, [0; 64]),
            uint(2, 1),
            uint(3, core::clock_micros().unwrap() / 1_000_000 + 60),
            bytes(4, b"{}"),
        ]
        .concat();
        let wire = bytes(
            1,
            security::encrypt(&channel.key, &[1; 12], &invalid).unwrap(),
        );
        assert!(channel.decode(Operation::Query, &wire).is_err());
        assert!(channel.expires_at().is_none());
        assert!(channel.encode(Operation::Get, b"{}").is_err());
    }

    #[test]
    fn secure_responses_are_authenticated_scoped_fresh_and_single_use() {
        let mut channel = Channel::new().unwrap();
        channel.expires = Some(core::clock_micros().unwrap() / 1_000_000 + 60);
        let payload = security::encrypt(&channel.key, &[2; 12], b"fixture").unwrap();
        let mut corrupt = payload.clone();
        corrupt[12] ^= 1;
        let id = *channel.id;
        let packet =
            |cipher: &[u8], channel_id: &[u8]| [bytes(1, cipher), bytes(3, channel_id)].concat();
        assert!(
            channel
                .decode(Operation::Get, &packet(&corrupt, &id))
                .is_err()
        );
        assert!(
            channel
                .decode(Operation::Get, &packet(&payload, &[0; 32]))
                .is_err()
        );
        let wire = packet(&payload, &id);
        assert_eq!(
            channel.decode(Operation::Get, &wire).unwrap().as_slice(),
            b"fixture"
        );
        assert!(channel.decode(Operation::Check, &wire).is_err());
        channel.expires = Some(0);
        assert_eq!(
            channel.decode(Operation::Check, &wire).unwrap_err().code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        assert!(channel.encode(Operation::Check, b"{}").is_err());
    }
}
