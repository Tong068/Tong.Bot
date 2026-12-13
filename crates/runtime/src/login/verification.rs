use super::*;
use serde::Deserialize;
use tokio::sync::oneshot;
use uuid::Uuid;
use zeroize::ZeroizeOnDrop;

#[derive(Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(super) enum Prompt {
    Captcha {
        url: String,
        uin: u32,
    },
    SmsRequest {
        phone_num: Option<String>,
        uplink: bool,
        receive: bool,
    },
    SmsIssue {
        stage: &'static str,
        method: Option<&'static str>,
        remote_code: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_at: Option<u64>,
    },
    VerifyUin {
        #[serde(skip)]
        expected: u32,
    },
    Sms {
        resend_at: u64,
        invalid: bool,
        phone_num: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    DeviceChoice {
        sms: bool,
    },
    UplinkSms {
        phone_num: Option<String>,
        send_to: String,
        sms: String,
        retry_at: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Phone {
        url: String,
        device: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        sms_error: Option<&'static str>,
    },
    Device {
        url: String,
    },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub id: Uuid,
    pub expires_at: u64,
    #[serde(flatten)]
    pub(super) prompt: Prompt,
}

#[derive(Deserialize, ZeroizeOnDrop)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    Captcha { ticket: String, randstr: String },
    SendSms,
    RequestUplink,
    RetrySms,
    VerifyUin { uin: String },
    Sms { code: String },
    Device,
    Phone,
    CheckUplink,
    Continue,
}

struct Pending {
    challenge: Challenge,
    sender: oneshot::Sender<Answer>,
}

#[derive(Default)]
pub(crate) struct Verification(std::sync::Mutex<Option<Pending>>);

pub(super) struct Waiting<'a> {
    slot: &'a Verification,
    id: Uuid,
    pub receiver: oneshot::Receiver<Answer>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.slot
            .0
            .lock()
            .unwrap()
            .take_if(|pending| pending.challenge.id == self.id);
    }
}

impl Verification {
    pub(super) fn present(&self, prompt: Prompt, expires_at: u64) -> Waiting<'_> {
        let (sender, receiver) = oneshot::channel();
        let id = Uuid::new_v4();
        let challenge = Challenge {
            id,
            expires_at,
            prompt,
        };
        *self.0.lock().unwrap() = Some(Pending { challenge, sender });
        Waiting {
            slot: self,
            id,
            receiver,
        }
    }

    pub fn current(&self) -> Result<Option<Challenge>> {
        let now = core::clock_micros()? / 1000;
        Ok(self
            .0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|pending| pending.challenge.expires_at > now)
            .map(|pending| pending.challenge.clone()))
    }

    pub fn submit(&self, id: Uuid, answer: Answer) -> Result<()> {
        let now = core::clock_micros()? / 1000;
        let mut slot = self.0.lock().unwrap();
        let stale = Error {
            code: "LOGIN_CHALLENGE_EXPIRED",
        };
        let challenge = &slot.as_ref().ok_or_else(|| stale.clone())?.challenge;
        check(challenge.id == id && challenge.expires_at > now, stale.code)?;
        match (&challenge.prompt, &answer) {
            (Prompt::Captcha { .. }, Answer::Captcha { ticket, randstr }) => {
                let valid = |field: &str, max| {
                    !field.is_empty()
                        && field.len() <= max
                        && field.bytes().all(|byte| byte.is_ascii_graphic())
                };
                check(
                    valid(ticket, 8192) && !ticket.starts_with("terror_") && valid(randstr, 256),
                    "LOGIN_CAPTCHA_INVALID",
                )?;
            }
            (Prompt::SmsRequest { receive: true, .. }, Answer::SendSms)
            | (Prompt::SmsRequest { uplink: true, .. }, Answer::RequestUplink)
            | (
                Prompt::SmsRequest { .. }
                | Prompt::SmsIssue { .. }
                | Prompt::VerifyUin { .. }
                | Prompt::UplinkSms { .. }
                | Prompt::Sms { .. },
                Answer::Phone,
            )
            | (Prompt::DeviceChoice { .. }, Answer::Device | Answer::Phone)
            | (Prompt::Phone { .. }, Answer::Continue)
            | (Prompt::Phone { device: true, .. }, Answer::Device) => {}
            (Prompt::VerifyUin { expected }, Answer::VerifyUin { uin }) => {
                check(*uin == expected.to_string(), "LOGIN_VERIFY_UIN_MISMATCH")?
            }
            (
                Prompt::SmsIssue {
                    retry_at: Some(retry_at),
                    ..
                },
                Answer::RetrySms,
            ) => check(now >= *retry_at, "LOGIN_SMS_COOLDOWN")?,
            (Prompt::UplinkSms { retry_at, .. }, Answer::CheckUplink) => {
                check(now >= *retry_at, "LOGIN_UPLINK_SMS_COOLDOWN")?
            }
            (Prompt::Sms { resend_at, .. }, Answer::SendSms) => {
                check(now >= *resend_at, "LOGIN_SMS_COOLDOWN")?
            }
            (Prompt::Sms { .. }, Answer::Sms { code }) => check(
                code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()),
                "LOGIN_SMS_FORMAT",
            )?,
            _ => {
                return Err(Error {
                    code: "LOGIN_CHALLENGE_MISMATCH",
                });
            }
        }
        slot.take().unwrap().sender.send(answer).map_err(|_| stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenges_are_scoped_expiring_and_consumed_only_on_valid_input() {
        let now = core::clock_micros().unwrap() / 1000;
        let instance = Verification::default();
        let other = Verification::default();
        let prompt = Prompt::Sms {
            resend_at: now + 60_000,
            invalid: false,
            phone_num: None,
            message: None,
        };
        let expired = instance.present(prompt.clone(), now);
        assert!(instance.current().unwrap().is_none());
        drop(expired);
        let mut waiting = instance.present(prompt.clone(), now + 180_000);
        let _other = other.present(prompt, now + 180_000);
        let id = instance.current().unwrap().unwrap().id;
        let sms = |code: &str| Answer::Sms {
            code: code.to_owned(),
        };
        assert_eq!(
            other.submit(id, sms("012345")).unwrap_err().code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        assert_eq!(
            instance.submit(id, Answer::Device).unwrap_err().code,
            "LOGIN_CHALLENGE_MISMATCH"
        );
        assert_eq!(
            instance.submit(id, Answer::SendSms).unwrap_err().code,
            "LOGIN_SMS_COOLDOWN"
        );
        for code in ["", "11223", "12 345", "１２３４５６", "1234567"] {
            assert_eq!(
                instance.submit(id, sms(code)).unwrap_err().code,
                "LOGIN_SMS_FORMAT"
            );
        }
        instance.submit(id, sms("012345")).unwrap();
        assert!(
            matches!(&waiting.receiver.try_recv().unwrap(), Answer::Sms {code} if code == "012345")
        );
        assert_eq!(
            instance.submit(id, sms("012345")).unwrap_err().code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        assert!(other.current().unwrap().is_some());
    }

    #[test]
    fn phone_answers_are_bound_to_the_current_step_and_cannot_confirm_device_qr() {
        let now = core::clock_micros().unwrap() / 1000;
        let instance = Verification::default();
        let url = "https://accounts.qq.com/safe/verify?sig=fixture".to_owned();
        let phone = |device| Prompt::Phone {
            url: url.clone(),
            device,
            sms_error: None,
        };
        let expired = instance.present(phone(true), now);
        assert_eq!(
            instance
                .submit(expired.id, Answer::Continue)
                .unwrap_err()
                .code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        let choice = instance.present(Prompt::DeviceChoice { sms: false }, now + 180_000);
        drop(expired);
        for answer in [Answer::SendSms, Answer::Continue] {
            assert_eq!(
                instance.submit(choice.id, answer).unwrap_err().code,
                "LOGIN_CHALLENGE_MISMATCH"
            );
        }
        instance.submit(choice.id, Answer::Phone).unwrap();
        let prompt = instance.present(phone(false), now + 180_000);
        drop(choice);
        for answer in [
            Answer::Device,
            Answer::SendSms,
            Answer::Sms {
                code: "123456".into(),
            },
        ] {
            assert_eq!(
                instance.submit(prompt.id, answer).unwrap_err().code,
                "LOGIN_CHALLENGE_MISMATCH"
            );
        }
        instance.submit(prompt.id, Answer::Continue).unwrap();
        assert_eq!(
            instance
                .submit(prompt.id, Answer::Continue)
                .unwrap_err()
                .code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        let switch = instance.present(phone(true), now + 180_000);
        instance.submit(switch.id, Answer::Device).unwrap();
        let scan = instance.present(Prompt::Device { url }, now + 180_000);
        assert_eq!(
            instance.submit(scan.id, Answer::Continue).unwrap_err().code,
            "LOGIN_CHALLENGE_MISMATCH"
        );
    }

    #[test]
    fn captcha_failure_or_cancel_cannot_advance_login() {
        let instance = Verification::default();
        let waiting = instance.present(
            Prompt::Captcha {
                url: "https://t.captcha.qq.com/?sid=test".into(),
                uin: 12345678,
            },
            core::clock_micros().unwrap() / 1000 + 180_000,
        );
        let id = instance.current().unwrap().unwrap().id;
        for ticket in ["", "terror_123", "ticket\n"] {
            let error = instance
                .submit(
                    id,
                    Answer::Captcha {
                        ticket: ticket.into(),
                        randstr: "value".into(),
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, "LOGIN_CAPTCHA_INVALID");
        }
        drop(waiting);
        assert!(instance.current().unwrap().is_none());
    }
}
