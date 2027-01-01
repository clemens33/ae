//! The only remote store. Relative paths come from validated owner fields.
use super::{Answer, Call, Setup};
use crate::json::{self, Value};

pub(super) fn start(call: &Call) -> Answer {
    let (code, out) = crate::transport::run_cards_gh(&call.program, &call.args, &call.body).unzip();
    Answer {
        code,
        out: out.unwrap_or_default(),
    }
}

type Reply<T> = Result<T, String>;
pub(super) const UNREACHABLE: &str = "GitHub is not reachable";

impl Setup {
    fn request(&self, endpoint: &str, body: Option<&str>) -> Reply<Value> {
        let method = if body.is_some() { "PATCH" } else { "GET" };
        let api = ["api", "--hostname", "github.com", "--method"];
        let mut args = Vec::from(api.map(str::to_owned));
        args.extend([method.to_owned(), endpoint.to_owned()]);
        let mut data = Vec::new();
        if let Some(s) = body {
            let input = self.dir.join(crate::launch::generate_uuid());
            let path = input.to_str().ok_or(UNREACHABLE)?;
            args.extend(["--input".to_owned(), path.to_owned()]);
            data = Value::obj([("body", Value::str(s))]).render().into_bytes();
        }
        let reply = super::gh(&Call {
            program: self.gh.clone(),
            args,
            body: data,
        });
        let value = std::str::from_utf8(&reply.out)
            .ok()
            .and_then(|s| json::parse(s).ok());
        match (reply.code, value) {
            (Some(0), Some(v)) => Ok(v),
            (Some(4), _) => Err("no access with the active gh login".into()),
            (Some(1), Some(v)) if matches!(v.get_str("status"), Some("401" | "403" | "404")) => {
                Err("no access with the active gh login".into())
            }
            _ => Err(UNREACHABLE.into()),
        }
    }

    pub(super) fn private(&self) -> Reply<()> {
        let v = self.request(&format!("repos/{}", self.repo), None)?;
        if v.get("private") != Some(&Value::Bool(true))
            || v.get_str("full_name") != Some(&self.repo)
        {
            return Err("check the private repository".into());
        }
        Ok(())
    }

    pub(super) fn issue(&self, n: u64, body: Option<&str>) -> Reply<String> {
        let path = format!("repos/{}/issues/{n}", self.repo);
        let v = self.request(&path, body)?;
        let url = format!("https://api.github.com/{path}");
        if v.get("number") != Some(&Value::Num(i64::try_from(n).map_err(|_| UNREACHABLE)?))
            || v.get_str("url") != Some(&url)
            || v.get("pull_request").is_some()
        {
            return Err(format!("issue {n} holds another text"));
        }
        match v.get("body") {
            Some(Value::Str(s)) if body.is_none_or(|b| b == s) => Ok(s.clone()),
            Some(Value::Null) if body.is_none() => Ok(String::new()),
            _ => Err(UNREACHABLE.into()),
        }
    }
}
