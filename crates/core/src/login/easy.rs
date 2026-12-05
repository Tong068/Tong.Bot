//! NT EasyLogin wire facts from the pinned desktop protocol. Saved A1 stays
//! local; only encrypted login bodies reach the signing service.
pub const KEY_EXCHANGE: &str = "trpc.login.ecdh.EcdhService.SsoKeyExchange";
pub const EASY_LOGIN: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginEasyLogin";
use crate::{
    Error, Result, check,
    codec::{self, bytes as b, uint as u},
    message_actions::{nested, text},
    security,
};
use p256::{PublicKey, SecretKey, elliptic_curve::sec1::ToEncodedPoint};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SERVER: &str = "049d1423332735980edabe7e9ea451b3395b6f35250db8fc56f25889f628cbae3e8e73077914071eeebc108f4e0170057792bb17aa303af652313d17c1ac815e79";
const VERIFY: &str = "e2733bf403149913cbf80c7a95168bd4ca6935ee53cd39764beebe2e007e3aee";
pub struct Exchange {
    secret: SecretKey,
}
pub struct SessionKey {
    key: Zeroizing<[u8; 32]>,
    ticket: Zeroizing<Vec<u8>>,
}
pub struct Tickets {
    pub a1: Zeroizing<Vec<u8>>,
    pub a2: Zeroizing<Vec<u8>>,
    pub d2: Zeroizing<Vec<u8>>,
    pub d2_key: Zeroizing<Vec<u8>>,
}
fn required(f: &[codec::Field], tag: u32) -> Result<&[u8]> {
    codec::blob(f, tag)?
        .filter(|b| !b.is_empty() && b.len() <= 32768)
        .ok_or(Error {
            code: "EASY_LOGIN_FIELD_MISSING",
        })
}
fn shared(secret: &SecretKey, peer: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let peer = PublicKey::from_sec1_bytes(peer).map_err(|_| Error {
        code: "EASY_LOGIN_PEER_INVALID",
    })?;
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    Ok(Zeroizing::new((*shared.raw_secret_bytes()).into()))
}
impl Exchange {
    pub fn new() -> Result<Self> {
        let seed = Zeroizing::new(crate::random::<32>()?);
        let secret = SecretKey::from_slice(seed.as_ref()).map_err(|_| Error {
            code: "ENTROPY_UNAVAILABLE",
        })?;
        Ok(Self { secret })
    }
    pub fn request(&self, uin: u32, guid: &[u8; 16], timestamp: u32) -> Result<Vec<u8>> {
        check(uin > 0, "LOGIN_ACCOUNT_MISMATCH")?;
        let public = self.secret.public_key().to_encoded_point(false);
        let key = shared(&self.secret, &hex::decode(SERVER).unwrap())?;
        let plaintext = Zeroizing::new([b(1, uin.to_string()), b(2, guid)].concat());
        let encrypted = security::encrypt(&key, &crate::random()?, &plaintext)?;
        let proof = [
            public.as_bytes(),
            &1u32.to_be_bytes(),
            &encrypted,
            &0u32.to_be_bytes(),
            &timestamp.to_be_bytes(),
        ]
        .concat();
        let verify = security::encrypt(
            &hex::decode(VERIFY).unwrap().try_into().unwrap(),
            &crate::random()?,
            &Sha256::digest(proof),
        )?;
        Ok([
            b(1, public.as_bytes()),
            u(2, 1),
            b(3, encrypted),
            u(4, timestamp.into()),
            b(5, verify),
        ]
        .concat())
    }
    pub fn response(&self, body: &[u8]) -> Result<SessionKey> {
        let f = codec::decode(body, 64)?;
        let key = shared(&self.secret, required(&f, 3)?)?;
        let plain = Zeroizing::new(security::decrypt(&key, required(&f, 1)?)?);
        let f = codec::decode(&plain, 32)?;
        check(
            codec::scalar(&f, 3)?.is_some_and(|n| n > 0 && n <= u32::MAX.into()),
            "EASY_LOGIN_KEY_EXPIRED",
        )?;
        let key = required(&f, 1)?.try_into().map_err(|_| Error {
            code: "EASY_LOGIN_KEY_LENGTH",
        })?;
        Ok(SessionKey {
            key: Zeroizing::new(key),
            ticket: Zeroizing::new(required(&f, 2)?.to_vec()),
        })
    }
}
impl SessionKey {
    pub fn request(&self, uin: u32, guid: &[u8; 16], name: &str, a1: &[u8]) -> Result<Vec<u8>> {
        check(
            uin > 0 && !a1.is_empty() && a1.len() <= 32768 && !name.is_empty() && name.len() <= 255,
            "EASY_LOGIN_INPUT",
        )?;
        let head = [
            b(1, b(1, uin.to_string())),
            b(2, [b(1, "Linux"), b(2, name), u(3, 7), b(4, guid)].concat()),
            b(
                3,
                [
                    b(1, "Linux"),
                    u(2, 1600001615),
                    b(3, "com.tencent.qq"),
                    b(5, crate::QUA),
                ]
                .concat(),
            ),
            b(5, []),
            b(7, u(1, 1)),
        ]
        .concat();
        let plain = Zeroizing::new([b(1, head), b(2, b(1, a1))].concat());
        Ok([
            b(1, self.ticket.as_slice()),
            b(3, security::encrypt(&self.key, &crate::random()?, &plain)?),
            u(4, 1),
        ]
        .concat())
    }
    pub fn response(&self, body: &[u8], uin: u32) -> Result<Tickets> {
        let f = codec::decode(body, 64)?;
        if let Some(ticket) = codec::blob(&f, 1)? {
            check(
                ticket.is_empty() || ticket == self.ticket.as_slice(),
                "EASY_LOGIN_TICKET_MISMATCH",
            )?;
        }
        let plain = Zeroizing::new(security::decrypt(&self.key, required(&f, 3)?)?);
        let f = codec::decode(&plain, 64)?;
        let head = nested(&f, 1)?;
        if codec::blob(&head, 1)?.is_some() {
            check(
                text(&nested(&head, 1)?, 1)? == uin.to_string(),
                "LOGIN_ACCOUNT_MISMATCH",
            )?;
        }
        if let Some(e) = codec::blob(&head, 4)? {
            let e = codec::decode(e, 64)?;
            check(
                codec::scalar(&e, 1)?.unwrap_or(0) == 0,
                "EASY_LOGIN_REJECTED",
            )?;
        }
        let tickets = nested(&nested(&f, 2)?, 1)?;
        let d2_key = required(&tickets, 6)?;
        check(d2_key.len() == 16, "EASY_LOGIN_KEY_LENGTH")?;
        Ok(Tickets {
            a1: Zeroizing::new(required(&tickets, 3)?.to_vec()),
            a2: Zeroizing::new(required(&tickets, 4)?.to_vec()),
            d2: Zeroizing::new(required(&tickets, 5)?.to_vec()),
            d2_key: Zeroizing::new(d2_key.to_vec()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_exchange_and_login_bind_identity_and_require_real_tickets() {
        let client = Exchange::new().unwrap();
        let server = SecretKey::from_slice(&[7; 32]).unwrap();
        let request = client.request(12345678, &[8; 16], 123).unwrap();
        let request = codec::decode(&request, 64).unwrap();
        let key = shared(&server, required(&request, 1).unwrap()).unwrap();
        let secret = [b(1, [9; 32]), b(2, "session-ticket"), u(3, 600)].concat();
        let response = [
            b(1, security::encrypt(&key, &[1; 12], &secret).unwrap()),
            b(3, server.public_key().to_encoded_point(false).as_bytes()),
        ]
        .concat();
        let session = client.response(&response).unwrap();
        let request = session
            .request(12345678, &[8; 16], "synthetic", b"local-A1")
            .unwrap();
        let outer = codec::decode(&request, 64).unwrap();
        let plain = security::decrypt(&[9; 32], required(&outer, 3).unwrap()).unwrap();
        let f = codec::decode(&plain, 64).unwrap();
        assert_eq!(
            text(&nested(&nested(&f, 1).unwrap(), 1).unwrap(), 1).unwrap(),
            "12345678"
        );
        assert_eq!(required(&nested(&f, 2).unwrap(), 1).unwrap(), b"local-A1");
        let tickets = [
            b(3, "new-A1"),
            b(4, "new-A2"),
            b(5, "new-D2"),
            b(6, [5; 16]),
        ]
        .concat();
        for (owner, code, missing, ok) in [
            (12345678, 0, false, true),
            (87654321, 0, false, false),
            (12345678, 7, false, false),
            (12345678, 0, true, false),
        ] {
            let common = [
                b(
                    1,
                    [b(1, b(1, owner.to_string())), b(4, u(1, code))].concat(),
                ),
                b(2, b(1, if missing { vec![] } else { tickets.clone() })),
            ]
            .concat();
            let wire = b(3, security::encrypt(&[9; 32], &[2; 12], &common).unwrap());
            let result = session.response(&wire, 12345678);
            assert_eq!(result.is_ok(), ok);
            if let Ok(t) = result {
                assert_eq!(t.d2.as_slice(), b"new-D2");
            }
            let mut damaged = wire;
            *damaged.last_mut().unwrap() ^= 1;
            assert!(session.response(&damaged, 12345678).is_err());
        }
        assert!(session.response(&[], 12345678).is_err());
    }
}
