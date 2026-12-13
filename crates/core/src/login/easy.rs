//! NT EasyLogin wire facts from the pinned desktop protocol. Saved A1 stays
//! local; only encrypted login bodies reach the signing service.
pub const KEY_EXCHANGE: &str = "trpc.login.ecdh.EcdhService.SsoKeyExchange";
pub const EASY_LOGIN: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginEasyLogin";
pub const UNUSUAL_LOGIN: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginEasyLoginUnusualDevice";
pub const UNUSUAL_DEVICE: u64 = 140022011;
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
pub(super) struct LoginResponse {
    pub fields: Vec<codec::Field>,
    pub head: Vec<codec::Field>,
    pub verified_header_uin: Option<u32>,
}
#[derive(Default)]
pub(super) struct LoginHeader<'a> {
    pub linux_password_version: Option<&'a str>,
    pub country_code: Option<u32>,
    pub cookie: &'a [u8],
    pub long_cookie: &'a [u8],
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
        self.request_profile(crate::profile::Profile::Linux, uin, guid, name, a1)
    }
    pub fn request_profile(
        &self,
        profile: crate::profile::Profile,
        uin: u32,
        guid: &[u8; 16],
        name: &str,
        a1: &[u8],
    ) -> Result<Vec<u8>> {
        self.request_body(profile, uin, guid, name, a1, None)
    }
    /// Same NT key-exchange session and original A1 as the rejected EasyLogin.
    pub fn mac_device_request(
        &self,
        uin: u32,
        guid: &[u8; 16],
        name: &str,
        a1: &[u8],
        proof: &[u8],
    ) -> Result<Vec<u8>> {
        check(
            !proof.is_empty() && proof.len() <= 32768,
            "MAC_DEVICE_PROOF_INVALID",
        )?;
        self.request_body(
            crate::profile::Profile::Mac,
            uin,
            guid,
            name,
            a1,
            Some(proof),
        )
    }
    fn request_body(
        &self,
        profile: crate::profile::Profile,
        uin: u32,
        guid: &[u8; 16],
        name: &str,
        a1: &[u8],
        proof: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        check(!a1.is_empty() && a1.len() <= 32768, "EASY_LOGIN_INPUT")?;
        let mut body = Zeroizing::new(b(1, a1));
        if let Some(proof) = proof {
            body.extend(b(2, proof));
        }
        self.encode(profile, uin, guid, name, &body, LoginHeader::default())
    }
    pub(super) fn encode(
        &self,
        profile: crate::profile::Profile,
        uin: u32,
        guid: &[u8; 16],
        name: &str,
        body: &[u8],
        header: LoginHeader<'_>,
    ) -> Result<Vec<u8>> {
        check(
            uin > 0 && !name.is_empty() && name.len() <= 255,
            "EASY_LOGIN_INPUT",
        )?;
        let mut account = b(1, uin.to_string());
        if let Some(country_code) = header.country_code {
            account.extend(u(2, country_code.into()));
        }
        let mut app = [
            b(1, header.linux_password_version.unwrap_or(profile.kernel())),
            u(2, profile.app_id().into()),
            b(3, "com.tencent.qq"),
        ]
        .concat();
        if header.linux_password_version.is_none() {
            app.extend(b(5, profile.qua()));
        }
        let mut head = Zeroizing::new(
            [
                b(1, account),
                b(
                    2,
                    [
                        b(1, profile.os()),
                        b(2, name),
                        u(3, profile.nt_platform()),
                        b(4, guid),
                    ]
                    .concat(),
                ),
                b(3, app),
            ]
            .concat(),
        );
        if !header.cookie.is_empty() {
            head.extend(b(5, b(1, header.cookie)));
        } else if header.linux_password_version.is_none() {
            head.extend(b(5, []));
        }
        head.extend(b(7, u(1, 1)));
        if !header.long_cookie.is_empty() {
            head.extend(b(8, b(1, header.long_cookie)));
        }
        let mut plain = Zeroizing::new(b(1, &*head));
        plain.extend(b(2, body));
        Ok([
            b(1, self.ticket.as_slice()),
            b(3, security::encrypt(&self.key, &crate::random()?, &plain)?),
            u(4, 1),
        ]
        .concat())
    }
    pub(super) fn decode_response(&self, body: &[u8], uin: u32) -> Result<LoginResponse> {
        let f = codec::decode(body, 64)?;
        if let Some(ticket) = codec::blob(&f, 1)? {
            check(
                ticket.is_empty() || ticket == self.ticket.as_slice(),
                "EASY_LOGIN_TICKET_MISMATCH",
            )?;
        }
        let plain = Zeroizing::new(security::decrypt(&self.key, required(&f, 3)?)?);
        let fields = codec::decode(&plain, 64)?;
        let head = nested(&fields, 1)?;
        let verified_header_uin = if codec::blob(&head, 1)?.is_some() {
            let account = text(&nested(&head, 1)?, 1)?;
            check(
                !account.is_empty() && account != "0",
                "LOGIN_HEADER_ACCOUNT_MISSING",
            )?;
            check(account == uin.to_string(), "LOGIN_HEADER_ACCOUNT_MISMATCH")?;
            Some(uin)
        } else {
            None
        };
        Ok(LoginResponse {
            fields,
            head,
            verified_header_uin,
        })
    }
    /// Authenticated public error number only; never expose the server's text,
    /// challenge, tickets or identity in diagnostics.
    pub fn rejection_code(&self, body: &[u8], uin: u32) -> Result<Option<u64>> {
        let head = self.decode_response(body, uin)?.head;
        codec::blob(&head, 4)?
            .map(|e| codec::scalar(&codec::decode(e, 64)?, 1).map(|n| n.unwrap_or(0)))
            .transpose()
            .map(|n| n.filter(|n| *n != 0))
    }
    /// Only an authenticated, account-bound unusual-device rejection may
    /// supply the challenge. It is held in memory, never logged or persisted.
    pub fn mac_device_challenge(&self, body: &[u8], uin: u32) -> Result<Zeroizing<Vec<u8>>> {
        check(
            self.rejection_code(body, uin)? == Some(UNUSUAL_DEVICE),
            "MAC_DEVICE_CHALLENGE_REQUIRED",
        )?;
        let fields = self.decode_response(body, uin)?.fields;
        let body = security::strict_fields(required(&fields, 2)?, &[(1, 2), (2, 2), (3, 2)])?;
        let protect =
            security::strict_fields(required(&body, 3)?, &[(1, 2), (2, 2), (3, 2), (4, 2)])?;
        Ok(Zeroizing::new(required(&protect, 2)?.to_vec()))
    }
    pub fn response(&self, body: &[u8], uin: u32) -> Result<Tickets> {
        let response = self.decode_response(body, uin)?;
        if let Some(e) = codec::blob(&response.head, 4)? {
            let e = codec::decode(e, 64)?;
            check(
                codec::scalar(&e, 1)?.unwrap_or(0) == 0,
                "EASY_LOGIN_REJECTED",
            )?;
        }
        Self::tickets(&nested(&response.fields, 2)?)
    }
    pub(super) fn tickets(body: &[codec::Field]) -> Result<Tickets> {
        let tickets = nested(body, 1)?;
        let d2_key = required(&tickets, 6)?;
        check(d2_key.len() == 16, "EASY_LOGIN_KEY_LENGTH")?;
        let a1 = codec::blob(&tickets, 3)?.unwrap_or_default();
        check(
            a1.len() <= 32768 && !a1.is_empty(),
            "EASY_LOGIN_FIELD_MISSING",
        )?;
        Ok(Tickets {
            a1: Zeroizing::new(a1.to_vec()),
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
    fn new_device_can_use_the_authenticated_header_only_if_the_result_omits_its_number() {
        use crate::login::password::{Login, NEW_DEVICE, PASSWORD, Reply};

        let uin = 3_200_000_001u32;
        let session = SessionKey {
            key: Zeroizing::new([9; 32]),
            ticket: Zeroizing::new(b"session".to_vec()),
        };
        let mut login = Login::new(
            crate::profile::Profile::Linux,
            uin,
            [1; 16],
            Zeroizing::new("test-password".into()),
            1234,
        )
        .unwrap();
        let tickets = [b(3, "a1"), b(4, "a2"), b(5, "d2"), b(6, [2; 16])].concat();
        let user = b(1, b(1, uin.to_string()));
        let account = u(1, uin.into());
        let reply = |header: &[u8], number: &[u8], uid: &str, tag: u32| {
            let head = [header, &b(7, u(1, 1))].concat();
            let info = [number, &b(2, uid), &b(3, b(1, "Test"))].concat();
            let body = [b(1, &tickets), b(tag, info)].concat();
            let plain = [b(1, head), b(2, body)].concat();
            b(
                3,
                security::encrypt(&session.key, &[1; 12], &plain).unwrap(),
            )
        };
        for number in [&[][..], account.as_slice()] {
            let wire = reply(&user, number, "u_synthetic", 3);
            assert!(matches!(
                login.response(&session, NEW_DEVICE, &wire),
                Ok(Reply::Accepted(auth)) if auth.uid == "u_synthetic"
            ));
        }
        for (header, number, expected) in [
            (vec![], vec![], "LOGIN_RESULT_ACCOUNT_MISSING"),
            (b(1, []), vec![], "LOGIN_HEADER_ACCOUNT_MISSING"),
            (
                b(1, b(1, "12345678")),
                vec![],
                "LOGIN_HEADER_ACCOUNT_MISMATCH",
            ),
            (
                b(1, b(1, "12345678")),
                account.clone(),
                "LOGIN_HEADER_ACCOUNT_MISMATCH",
            ),
            (user.clone(), u(1, 0), "LOGIN_RESULT_ACCOUNT_MISSING"),
            (
                user.clone(),
                u(1, 12345678),
                "LOGIN_RESULT_ACCOUNT_MISMATCH",
            ),
            (
                user.clone(),
                u(1, (1 << 32) + u64::from(uin)),
                "LOGIN_RESULT_ACCOUNT_MISMATCH",
            ),
            (
                user.clone(),
                [account.clone(), account.clone()].concat(),
                "PROTO_DUPLICATE",
            ),
            (
                [user.clone(), user.clone()].concat(),
                vec![],
                "PROTO_DUPLICATE",
            ),
        ] {
            let wire = reply(&header, &number, "u_synthetic", 3);
            let result = login.response(&session, NEW_DEVICE, &wire);
            assert_eq!(result.err().unwrap().code, expected);
        }
        for (command, wire, expected) in [
            (NEW_DEVICE, reply(&user, &[], "", 3), "SESSION_UID_INVALID"),
            (
                PASSWORD,
                reply(&user, &[], "u_synthetic", 4),
                "LOGIN_RESULT_ACCOUNT_MISSING",
            ),
        ] {
            assert_eq!(
                login.response(&session, command, &wire).err().unwrap().code,
                expected
            );
        }
    }

    #[test]
    fn new_device_cookies_do_not_authorize_sms() {
        use crate::login::password::{DeviceChallenge, Login, PASSWORD, Reply};
        let session = SessionKey {
            key: Zeroizing::new([9; 32]),
            ticket: Zeroizing::new(b"session".to_vec()),
        };
        let mut login = Login::new(
            crate::profile::Profile::Linux,
            12345678,
            [42; 16],
            Zeroizing::new("test-password".into()),
            1234,
        )
        .unwrap();
        let wire = |code, link: &str, cookie| {
            let error = [u(1, code), b(5, link)].concat();
            let head = [b(4, error), cookie].concat();
            b(
                3,
                security::encrypt(&[9; 32], &[1; 12], &b(1, head)).unwrap(),
            )
        };
        let captcha = wire(
            140022008,
            "https://t.captcha.qq.com/?sid=sample",
            b(5, b(1, "captcha-only")),
        );
        assert!(matches!(
            login.response(&session, PASSWORD, &captcha),
            Ok(Reply::Captcha(_))
        ));
        let link = "https://accounts.qq.com/safe/verify?sig=example&uin-token=sample";
        let device = wire(140022010, link, b(8, b(1, "long-only")));
        assert!(matches!(
            login.response(&session, PASSWORD, &device),
            Ok(Reply::Verify(DeviceChallenge::NewDevice { urls, .. })) if urls == [link]
        ));
        for target in [link, ""] {
            let device = wire(140022010, target, b(5, b(1, "new-device-only")));
            assert!(matches!(
                login.response(&session, PASSWORD, &device),
                Ok(Reply::Verify(DeviceChallenge::NewDevice { .. }))
            ));
        }
    }

    #[test]
    fn mac_device_continuation_matches_reference_and_authenticates_challenge() {
        let session = SessionKey {
            key: Zeroizing::new([9; 32]),
            ticket: Zeroizing::new(b"synthetic-session-ticket".to_vec()),
        };
        let rows: std::collections::BTreeMap<String, String> =
            serde_json::from_str(include_str!("../../tests/fixtures/mac-lagrange-wire.json"))
                .unwrap();
        let expected = codec::decode(&hex::decode(&rows["device_login"]).unwrap(), 64).unwrap();
        let request = session
            .mac_device_request(
                12345678,
                &hex::decode("00112233445566778899aabbccddeeff")
                    .unwrap()
                    .try_into()
                    .unwrap(),
                "Synthetic",
                b"synthetic-A1",
                b"synthetic-device-proof",
            )
            .unwrap();
        let actual = codec::decode(&request, 64).unwrap();
        assert_eq!(
            required(&actual, 1).unwrap(),
            required(&expected, 1).unwrap()
        );
        // Field ordering is protobuf-defined, not encryption nonce-dependent.
        let canonical = |f: &[codec::Field]| {
            let p = security::decrypt(&[9; 32], required(f, 3).unwrap()).unwrap();
            let p = codec::decode(&p, 64).unwrap();
            let mut head = nested(&p, 1).unwrap();
            head.sort_by_key(|f| f.number);
            (head, nested(&p, 2).unwrap())
        };
        assert_eq!(canonical(&actual), canonical(&expected));
        assert!(
            session
                .mac_device_request(12345678, &[1; 16], "Synthetic", b"A1", &[])
                .is_err()
        );
        for (owner, code, protect, valid) in [
            (12345678, UNUSUAL_DEVICE, b(2, "challenge"), true),
            (87654321, UNUSUAL_DEVICE, b(2, "challenge"), false),
            (12345678, 0, b(2, "challenge"), false),
            (12345678, UNUSUAL_DEVICE, b(2, []), false),
            (
                12345678,
                UNUSUAL_DEVICE,
                [b(2, "challenge"), b(2, "again")].concat(),
                false,
            ),
            (12345678, UNUSUAL_DEVICE, u(2, 7), false),
        ] {
            let plain = [
                b(
                    1,
                    [b(1, b(1, owner.to_string())), b(4, u(1, code))].concat(),
                ),
                b(2, b(3, protect)),
            ]
            .concat();
            let mut wire = b(3, security::encrypt(&[9; 32], &[1; 12], &plain).unwrap());
            assert_eq!(session.mac_device_challenge(&wire, 12345678).is_ok(), valid);
            *wire.last_mut().unwrap() ^= 1;
            assert!(session.mac_device_challenge(&wire, 12345678).is_err());
        }
    }
    #[test]
    fn mac_easy_head_uses_darwin_app_qua_and_platform_inside_authenticated_encryption() {
        let session = SessionKey {
            key: Zeroizing::new([9; 32]),
            ticket: Zeroizing::new(b"session-ticket".to_vec()),
        };
        let request = session
            .request_profile(
                crate::profile::Profile::Mac,
                12345678,
                &[8; 16],
                "Macmini8_1",
                b"mac-A1",
            )
            .unwrap();
        let outer = codec::decode(&request, 64).unwrap();
        let plain = security::decrypt(&[9; 32], required(&outer, 3).unwrap()).unwrap();
        let f = codec::decode(&plain, 64).unwrap();
        let head = nested(&f, 1).unwrap();
        let client = nested(&head, 2).unwrap();
        let app = nested(&head, 3).unwrap();
        assert_eq!(text(&client, 1).unwrap(), "Mac");
        assert_eq!(codec::scalar(&client, 3).unwrap(), Some(5));
        assert_eq!(text(&app, 1).unwrap(), "22.6.0");
        assert_eq!(codec::scalar(&app, 2).unwrap(), Some(1600001602));
        assert_eq!(text(&app, 5).unwrap(), "V1_MAC_NQ_7.0.3_54395_GW_B");
        assert_eq!(required(&nested(&f, 2).unwrap(), 1).unwrap(), b"mac-A1");
    }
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
            if owner == 12345678 {
                assert_eq!(
                    session.rejection_code(&wire, 12345678).unwrap(),
                    (code != 0).then_some(code)
                );
            } else {
                assert_eq!(
                    session.rejection_code(&wire, 12345678).err().unwrap().code,
                    "LOGIN_HEADER_ACCOUNT_MISMATCH"
                );
            }
            if let Ok(t) = result {
                assert_eq!(t.d2.as_slice(), b"new-D2");
            }
            let mut damaged = wire;
            *damaged.last_mut().unwrap() ^= 1;
            assert!(session.response(&damaged, 12345678).is_err());
            assert!(session.rejection_code(&damaged, 12345678).is_err());
        }
        assert!(session.response(&[], 12345678).is_err());
    }
}
