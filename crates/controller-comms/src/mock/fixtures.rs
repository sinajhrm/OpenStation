//! The documents the mock controller answers with.
//!
//! Each constant follows an example document of the Application manual -
//! Robot Web Services, 3HAC050973-001 rev M (released with RobotWare 6.16),
//! read on 2026-12-23 at
//! `https://developercenter.robotstudio.com/api/rwsApi/<page>.html`; the
//! page is named at each one. The element names, the classes, the titles
//! and the property names are the example's (its slips included, such as
//! `modulemame`). The white space between tags is left out, and each value
//! is a `{name}` that [`fill`] replaces from the mock's state.
//!
//! Where the manual prints no example, the constant says so: it then has
//! only the class and the property names the manual lists, inside the
//! pattern every resource follows (index page, "Representation").
//!
//! Every value the mock puts in is invented (a controller name, a version,
//! a message text): the documents prove that the client reads the
//! documented shapes, and nothing about a controller.

/// `template` with each `{name}` replaced by its value from `values`,
/// escaped for XML. `{!name}` puts the value in as it is, for a part that
/// is already XML (a list of items). A `{...}` that names no value stays.
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        let known = tail.find('}').and_then(|close| {
            let key = &tail[..close];
            let (raw, name) = match key.strip_prefix('!') {
                Some(name) => (true, name),
                None => (false, key),
            };
            values
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (raw, *value, close))
        });
        match known {
            Some((raw, value, close)) => {
                if raw {
                    out.push_str(value);
                } else {
                    escape_into(&mut out, value);
                }
                rest = &tail[close + 1..];
            }
            None => {
                out.push('{');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Appends `text` with the five characters XML reserves written as
/// entities, and control characters (which XML 1.0 cannot carry) as
/// spaces.
fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
}

/// Index page, "Error handling": the answer to a request that failed, with
/// the controller's return code and message. `{!code}` is the whole
/// `<span class="code">` element, or nothing for a refusal without a code.
pub(crate) const ERROR: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rw</title><base href="{base}/"/></head><body><div class="status">{!code}<span class="msg">{msg}</span></div></body></html>"#;

/// The code element of [`ERROR`].
pub(crate) const ERROR_CODE: &str = r#"<span class="code">{code}</span>"#;

/// Index page, "Error handling": the answer of `/rw/retcode`, which
/// "returns a list of all the defined internal error codes with their
/// description"; `{!items}` is one [`RETCODE`] for each code.
// ASSUMPTION: the manual prints no document for `/rw/retcode`. The mock
// answers the pattern every resource follows (index, "Representation"),
// with one item for each code that holds the code's number, its name and
// its description as the properties `code`, `name` and `description`. The
// class `rw-retcode-li`, the title and the three property names are
// OpenStation's guess. Live controller checklist.
pub(crate) const RETCODES: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rw</title><base href="{base}/rw/retcode/"/></head><body><div class="state"><a href="" rel="self"/><ul>{!items}</ul></div></body></html>"#;

/// One return code of [`RETCODES`]; the shape is the same guess.
pub(crate) const RETCODE: &str = r#"<li class="rw-retcode-li" title="{code}"><span class="code">{code}</span><span class="name">{name}</span><span class="description">{description}</span></li>"#;

/// Page `ctrl_identity_get_page`. The example's `ctrl-id` ("available only
/// for RC") is left out: the mock is not a real controller.
pub(crate) const IDENTITY: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>controller</title><base href="{base}/ctrl/identity/" /></head><body><div class="state"><a href="" rel="self"></a><ul><li class="ctrl-identity-info" title="identity"><span class="ctrl-name">{ctrl-name}</span><span class="ctrl-type">{ctrl-type}</span><span class="ctrl-mac">00:00:00:00:00:00</span><span class="ctrl-level">System Level</span></li></ul></div></body></html>"#;

/// Page `rwsystem_get_system`. The option list is cut to the example's
/// first two options; its nesting is the example's.
pub(crate) const SYSTEM: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>system</title><base href="{base}/rw/system/"/></head><body><div class="state"><a href="" rel="self"/><ul><li class="sys-system-li" title="system"><span class="major">{major}</span><span class="minor">{minor}</span><span class="build">{build}</span><span class="revision">00</span><span class="sub-revision">00</span><span class="buildtag">OpenStation mock</span><span class="robapi-compatibility-revision">0</span><span class="title">RobotWare</span><span class="type">RobotWare</span><span class="description">Controller Software</span><span class="date">2026-01-01</span><span class="mctimestamp">#00:00:00/jan 01 2026#</span><span class="name">{rwversion}</span><span class="rwversion">{rwversion}</span><span class="sysid">{sysid}</span><span class="starttm">2026-01-01 T 00:00:00</span><span class="rwversionname">{rwversionname}</span></li><li class="sys-options-li" title="options"><a href="options" rel="self" /><ul><li class="sys-option-li" title="0"><span class="option">RobotWare Base</span></li><li class="sys-option-li" title="1"><span class="option">English</span></li><li class="sys-energy-li" title="energy"><a href="energy" rel="self"/></li><li class="sys-license-li" title="license"><a href="license" rel="self"/></li><li class="sys-products-li" title="products"><a href="products" rel="self"/></li></ul></li></ul></div></body></html>"#;

/// Page `panel_ctrlstate_get_page`.
pub(crate) const CTRLSTATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>panel</title><base href= "{base}/rw/panel/ctrlstate/" /></head><body><div class="state"><a href= "" rel="self"/><a href= "?action=show" rel="action"/><ul><li class="pnl-ctrlstate" title="ctrlstate"><span class="ctrlstate">{ctrlstate}</span></li></ul></div></body></html>"#;

/// Page `panel_opmode_get_page`.
pub(crate) const OPMODE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>panel</title><base href= "{base}/rw/panel/opmode/" /></head><body><div class="state"><a href= "" rel="self"/><a href= "?action=show" rel="action"/><ul><li class="pnl-opmode" title="opmode"><span class="opmode">{opmode}</span></li></ul></div></body></html>"#;

/// Page `panel_speedratio_get_page`.
pub(crate) const SPEEDRATIO: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>panel</title><base href= "{base}/rw/panel/speedratio/" /></head><body><div class="state"><a href= "" rel="self"/><a href= "?action=show" rel="action"/><ul><li class="pnl-speedratio" title="speedratio"><span class="speedratio">{speedratio}</span></li></ul></div></body></html>"#;

/// Page `rapid_execution_get_page`.
pub(crate) const EXECUTION: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rapid</title><base href="{base}/rw/rapid/"/></head><body><div class="state"><a href="execution" rel="self"></a><a href="execution?action=show" rel="action"></a><ul><li class="rap-execution" title="execution"><span class="ctrlexecstate">{ctrlexecstate}</span><span class="cycle">{cycle}</span></li></ul></div></body></html>"#;

/// Page `rapid_tasks_get_page`: the list; `{!items}` is one [`TASK`] for
/// each task.
pub(crate) const TASKS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rapid</title><base href="{base}/rw/rapid/"/></head><body><div class="state"><a href="tasks" rel="self"/><a href= "tasks?action=show" rel="action"/><ul>{!items}</ul></div></body></html>"#;

/// Page `rapid_tasks_get_page`: one task. `type`, `active` and
/// `motiontask` carry the example's values (`norm`, `On`, `TRUE`); the
/// manual does not list what else they can be.
pub(crate) const TASK: &str = r#"<li class="rap-task-li" title="{name}"><a href= "tasks/{name}" rel="self"/><span class="name">{name}</span><span class="type">norm</span><span class="taskstate">{taskstate}</span><span class="excstate">{excstate}</span><span class="active">On</span><span class="motiontask">TRUE</span></li>"#;

/// Page `rapid_task_pcp_get_page`: the program pointer and the motion
/// pointer, with the example's `modulemame`, and `begposition` where the
/// motion pointer's end stands. The `{m...}` values are the motion
/// pointer's.
pub(crate) const PCP: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rapid</title><base href="{base}/rw/rapid/"/></head><body><div class="state"><a href="tasks/{task}/pcp" rel="self"></a> <a href="tasks/{task}/pcp?action=show" rel="action"></a><ul><li class="pcp-info" title="progpointer"><span class="beginposition">{begin}</span><span class="endposition">{end}</span><span class="modulemame">{module}</span><span class="routinename">{routine}</span><span class="changecount">-1</span><span class="executiontype">normal</span></li><li class="pcp-info" title="motionpointer"><span class="beginposition">{mbegin}</span><span class="begposition">{mend}</span><span class="modulemame">{mmodule}</span><span class="routinename">{mroutine}</span><span class="executiontype">-1</span></li></ul></div></body></html>"#;

/// Page `rapid_modules_get_page`: the list; `{!items}` is one [`MODULE`]
/// for each module of the task.
pub(crate) const MODULES: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rapid</title><base href="{base}/rw/rapid/"/></head><body><div class="state"><a href="modules?task={task}" rel="self"></a><ul>{!items}</ul></div></body></html>"#;

/// Page `rapid_modules_get_page`: one module.
pub(crate) const MODULE: &str = r#"<li class="rap-module-info-li" title="{task}/{name}"><span class="name">{name}</span><span class="type">{type}</span></li>"#;

/// Page `msh_resources_page`: the mastership domains.
pub(crate) const MASTERSHIP: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>MasterShip</title><base href="{base}/rw/mastership/"/></head><body><div class="state"><a href="" rel="self"></a><a href="?action=show" rel="action"></a><ul><li class="msh-resource-li" title="cfg"><a href="cfg" rel="self"></a></li><li class="msh-resource-li" title="motion"><a href="motion" rel="self"></a></li><li class="msh-resource-li" title="rapid"><a href="rapid" rel="self"></a></li></ul></div></body></html>"#;

/// Page `user_rmmp_resource_page`: who holds remote access in manual mode.
pub(crate) const RMMP: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>ROBAPI2 User</title><base href="{base}/users/rmmp/" /></head><body><div class="state"><a href= "" rel="self"/><a href= "?action=show" rel="action"/><ul><li class="user-rmmp-poll-li" title="rmmp-poll"><a href= "poll" rel="poll"/></li><li class="user-rmmp" title="state"><span class="userid">0</span><span class="alias"/><span class="location"/><span class="application"/><span class="privilege">{privilege}</span><span class="rmmpheldbyme">{rmmpheldbyme}</span></li></ul></div></body></html>"#;

/// Page `user_rmmp_poll_page` (with the example's `tile=` for `title=`).
pub(crate) const RMMP_POLL: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>ROBAPI2 User</title><base href="{base}/users/rmmp/poll/" /></head><body><div class="state"><a href="" rel="self" /><a href="?action=show" rel="action" /><ul><li class="user-rmmp-poll" tile="state"><span class="code">{code}</span><span class="status">{status}</span></li></ul></div></body></html>"#;

/// Page `ios_signal_get_page`: one signal. The mock fills `phstate`, the
/// times and `quality` with the example's values and leaves `category`
/// empty.
pub(crate) const SIGNAL: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>io</title><base href="{base}/rw/iosystem/"/></head><body><div class="state"><a href="signals/{path}" rel="self"></a><a href="signals/{path}?action=show" rel="action"></a><ul><li class="ios-signal" title="{path}"><a href="devices/{unit}" rel="device"></a><span class="name">{name}</span><span class="type">{type}</span><span class="category"></span><span class="lvalue">{lvalue}</span><span class="lstate">{lstate}</span><span class="unitnm">{unit}</span><span class="phstate">valid</span><span class="pvalue">{lvalue}</span><span class="ltime-sec">0</span><span class="ltime-microsec">0</span><span class="ptime-sec">0</span><span class="ptime-microsec">0</span><span class="quality">1</span></li></ul></div></body></html>"#;

/// Page `ios_signal_get_page`: "…/{signal};state will return only the IO
/// signal value" (docs/plan/m6-rws.md, Fact 36).
// ASSUMPTION: the manual prints no document for the `;state` read. The
// mock answers the general pattern with one item of class
// `ios-signalstate`, titled with the signal's path, holding `lvalue` and
// `lstate`: by analogy with the subscription event `ios-signalstate-ev`
// (index, "Subscriptions"), whose properties are those two. Live checklist.
pub(crate) const SIGNAL_STATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>io</title><base href="{base}/rw/iosystem/"/></head><body><div class="state"><a href="signals/{path};state" rel="self"></a><ul><li class="ios-signalstate" title="{path}"><span class="lvalue">{lvalue}</span><span class="lstate">{lstate}</span></li></ul></div></body></html>"#;

/// Index page, "Representation": one page of the signal list. `{!next}`
/// is a [`SIGNALS_NEXT`] link when more signals follow, `{!items}` one
/// [`SIGNALS_ITEM`] for each signal of the page.
pub(crate) const SIGNALS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>io</title><base href="{base}/rw/iosystem/"/></head><body><div class="state"><a href="signals" rel="self"/>{!next}<ul>{!items}</ul></div></body></html>"#;

/// The link to the next page of [`SIGNALS`] ("If a list returns a link
/// with a rel=next attribute, then there are more items to retrieve").
pub(crate) const SIGNALS_NEXT: &str =
    r#"<a href="signals?start={start}&amp;limit={limit}" rel="next"/>"#;

/// One signal of [`SIGNALS`].
pub(crate) const SIGNALS_ITEM: &str = r#"<li class="ios-signal-li" title="{path}"><a href="signals/{path}" rel="self"/><span class="name">{name}</span><span class="type">{type}</span><span class="category"></span><span class="lvalue">{lvalue}</span><span class="lstate">{lstate}</span></li>"#;

/// Page `elog_domain_get_page`: the list; `{!items}` is one [`ELOG_ITEM`]
/// for each message.
pub(crate) const ELOG: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Elog</title><base href="{base}/rw/elog/"/></head><body><div class="state"><a href="{domain}" rel="self"></a><a href= "{domain}?action=show" rel="action"/><ul>{!items}</ul></div></body></html>"#;

/// Page `elog_domain_get_page`: one message. `{!text}` is an
/// [`ELOG_TEXT`], sent "only when lang parameter is provided".
pub(crate) const ELOG_ITEM: &str = r#"<li class="elog-message-li" title="/rw/elog/{domain}/{seq}"><a href="{domain}/{seq}" rel="self"></a><span class="msgtype">{msgtype}</span><span class="code">{code}</span><span class="src-name">{src-name}</span><span class="tstamp">{tstamp}</span><span class="argc">0</span>{!text}</li>"#;

/// The title and description of a message in [`ELOG_ITEM`]. The manual
/// names the two properties and prints no example with them.
pub(crate) const ELOG_TEXT: &str =
    r#"<span class="title">{title}</span><span class="desc">{desc}</span>"#;

/// Page `ms_mechunit_jointtarget_page`. The plan quotes the page's class
/// and property names (`rax_1` to `rax_6`, `eax_a` to `eax_f`) and not its
/// example document (docs/plan/m6-rws.md, Fact 41): this has those names
/// inside the general pattern.
// ASSUMPTION: the rest of the document is not documented: its `<title>`
// ("motionsystem"), the self link, an item without a title, and `eax_a` to
// `eax_f` fixed at 0 (the mock has no external axes). Live checklist.
pub(crate) const JOINTTARGET: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>motionsystem</title><base href="{base}/rw/motionsystem/"/></head><body><div class="state"><a href="mechunits/{mechunit}/jointtarget" rel="self"/><ul><li class="ms-jointtarget"><span class="rax_1">{rax_1}</span><span class="rax_2">{rax_2}</span><span class="rax_3">{rax_3}</span><span class="rax_4">{rax_4}</span><span class="rax_5">{rax_5}</span><span class="rax_6">{rax_6}</span><span class="eax_a">0</span><span class="eax_b">0</span><span class="eax_c">0</span><span class="eax_d">0</span><span class="eax_e">0</span><span class="eax_f">0</span></li></ul></div></body></html>"#;

/// Page `ms_mechunit_baseframe_page`. As for [`JOINTTARGET`]: the class
/// and the property names the page lists (`x y z q1 q2 q3 q4`) inside the
/// general pattern.
// ASSUMPTION: as for JOINTTARGET, the rest is not documented: the
// `<title>` ("motionsystem"), the self link and an item without a title.
// Live checklist.
pub(crate) const BASEFRAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>motionsystem</title><base href="{base}/rw/motionsystem/"/></head><body><div class="state"><a href="mechunits/{mechunit}/baseframe" rel="self"/><ul><li class="ms-mechunit-baseframe"><span class="x">{x}</span><span class="y">{y}</span><span class="z">{z}</span><span class="q1">{q1}</span><span class="q2">{q2}</span><span class="q3">{q3}</span><span class="q4">{q4}</span></li></ul></div></body></html>"#;

/// Pages `rapid_execution_subscribe_page` and `rapid_pcp_subscribe_page`:
/// the answer to a subscription, and the document of every event on the
/// WebSocket. `{!list}` is an [`EVENT_LIST`], or nothing when there is no
/// event (the manual's answer to a program pointer subscription has no
/// list at all).
pub(crate) const EVENT: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Event</title><base href="{base}/"/></head><body><div class="state"><a href="subscription/{group}" rel="group"/><a href="{ws}/poll/{group}" rel="self"/><a href="subscription/{group}?action=show" rel="action"/>{!list}</div></body></html>"#;

/// The list of [`EVENT`]; `{!items}` is one event item or several.
pub(crate) const EVENT_LIST: &str = r#"<ul>{!items}</ul>"#;

/// Page `rapid_execution_subscribe_page`: the execution state event.
pub(crate) const EVENT_EXEC: &str = r#"<li class="rap-ctrlexecstate-ev" title="ctrlexecstate"><a href="/rw/rapid/execution;ctrlexecstate" rel="self"/><span class="ctrlexecstate">{ctrlexecstate}</span></li>"#;

/// Page `rapid_pcp_subscribe_page`: the program pointer event, under the
/// class of the page's example (`rap-pp-ev`; the same page's resource list
/// calls it `rap-pcp-ev`).
pub(crate) const EVENT_PP: &str = r#"<li class="rap-pp-ev" title="pp"><a href="/rw/rapid/tasks/{task}/pcp;programpointerchange" rel="self"/><span class="module-name">{module}</span><span class="routine-name">{routine}</span><span class="BegPosLine">{begin-line}</span><span class="BegPosCol">{begin-col}</span><span class="EndPosLine">{end-line}</span><span class="EndPosCol">{end-col}</span></li>"#;

/// Index page, "Subscriptions": the signal event, with the slips of the
/// printed example put right (`< a`, the link that is never closed, and
/// `simulated>`).
pub(crate) const EVENT_SIGNAL: &str = r#"<li class="ios-signalstate-ev"><a href="/rw/iosystem/signals/{path};state" rel="self"/><span class="lvalue">{lvalue}</span><span class="lstate">{lstate}</span></li>"#;

/// The three panel events: `{name}` is `ctrlstate`, `opmode` or
/// `speedratio`.
// ASSUMPTION: a panel event has the shape of the execution state event: a
// title, a link to its resource, and one property named like the
// resource's own. The manual names the three classes (in its sample
// RWPanelSubscriber.py) and, for RobotWare 7, shows `pnl-speedratio-ev`
// with a `speedratio` property; the property names of the other two and
// the title are taken by analogy (docs/plan/m6-rws.md, Fact 39).
pub(crate) const EVENT_PANEL: &str = r#"<li class="pnl-{name}-ev" title="{name}"><a href="/rw/panel/{name}" rel="self"/><span class="{name}">{value}</span></li>"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::xhtml;

    #[test]
    fn fill_replaces_and_escapes() {
        assert_eq!(
            fill(
                "<a href=\"{path}\">{name}</a>{!items}{unknown}{",
                &[
                    ("path", "a&b"),
                    ("name", "<x> \"y\" 'z'"),
                    ("items", "<li/>")
                ]
            ),
            "<a href=\"a&amp;b\">&lt;x&gt; &quot;y&quot; &apos;z&apos;</a><li/>{unknown}{"
        );
        // A value is not read again: a `{name}` inside a value stays text.
        assert_eq!(
            fill("{a}{b}", &[("a", "{b}"), ("b", "2")]),
            "{b}2",
            "a value was taken for a template"
        );
        assert_eq!(fill("{a}", &[("a", "line\r\nbreak\u{0}")]), "line  break ");
        assert_eq!(fill("no names", &[("a", "1")]), "no names");
    }

    /// What goes in comes out of the reader unchanged, whatever characters
    /// it has: a controller message with markup in it cannot add an
    /// element to the document.
    #[test]
    fn filled_values_read_back_as_written() {
        let odd = "a <b> & \"c\" 'd' </span><span class=\"code\">7</span> {msg}";
        let code = fill(ERROR_CODE, &[("code", "-1073445879")]);
        let text = fill(
            ERROR,
            &[
                ("base", "http://127.0.0.1:80"),
                ("code", code.as_str()),
                ("msg", odd),
            ],
        );
        let doc = xhtml::parse(text.as_bytes()).unwrap();
        let status = doc.status.unwrap();
        assert_eq!(status.code, Some(-1_073_445_879));
        assert_eq!(status.msg.as_deref(), Some(odd));
        assert!(doc.items.is_empty());

        let text = fill(
            MODULE,
            &[("task", "T_ROB1"), ("name", odd), ("type", "ProgMod")],
        );
        let doc = xhtml::parse(text.as_bytes()).unwrap();
        assert_eq!(doc.items.len(), 1);
        assert_eq!(doc.items[0].span("name"), Some(odd));
        assert_eq!(doc.items[0].span("type"), Some("ProgMod"));
    }

    /// Every template is a document the reader takes whole, with the
    /// class the manual gives its item.
    #[test]
    fn every_template_reads_with_its_class() {
        for (template, class) in [
            (IDENTITY, "ctrl-identity-info"),
            (SYSTEM, "sys-system-li"),
            (CTRLSTATE, "pnl-ctrlstate"),
            (OPMODE, "pnl-opmode"),
            (SPEEDRATIO, "pnl-speedratio"),
            (EXECUTION, "rap-execution"),
            (TASK, "rap-task-li"),
            (PCP, "pcp-info"),
            (MODULE, "rap-module-info-li"),
            (MASTERSHIP, "msh-resource-li"),
            (RMMP, "user-rmmp"),
            (RMMP_POLL, "user-rmmp-poll"),
            (SIGNAL, "ios-signal"),
            (SIGNAL_STATE, "ios-signalstate"),
            (SIGNALS_ITEM, "ios-signal-li"),
            (ELOG_ITEM, "elog-message-li"),
            (JOINTTARGET, "ms-jointtarget"),
            (BASEFRAME, "ms-mechunit-baseframe"),
            (EVENT_EXEC, "rap-ctrlexecstate-ev"),
            (EVENT_PP, "rap-pp-ev"),
            (EVENT_SIGNAL, "ios-signalstate-ev"),
            (RETCODE, "rw-retcode-li"),
        ] {
            let doc = xhtml::parse(template.as_bytes()).unwrap();
            assert!(doc.item(class).is_some(), "no {class} in {template}");
        }
        for template in [ERROR, TASKS, MODULES, SIGNALS, ELOG, EVENT, RETCODES] {
            let text = fill(
                template,
                &[("items", ""), ("next", ""), ("list", ""), ("code", "")],
            );
            xhtml::parse(text.as_bytes()).unwrap();
        }
        let panel = fill(EVENT_PANEL, &[("name", "opmode"), ("value", "AUTO")]);
        let doc = xhtml::parse(panel.as_bytes()).unwrap();
        let event = doc.item("pnl-opmode-ev").unwrap();
        assert_eq!(event.span("opmode"), Some("AUTO"));
        assert_eq!(event.link("self"), Some("/rw/panel/opmode"));
    }
}
