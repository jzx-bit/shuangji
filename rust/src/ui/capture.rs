use super::*;
use chrono::{NaiveTime, Timelike};

#[derive(Default, Debug, PartialEq)]
pub(super) struct Capture {
    title: String,
    day: Option<NaiveDate>,
    time: Option<NaiveTime>,
    priority: Option<u8>,
    labels: Vec<String>,
}

mod dates;

impl Capture {
    pub fn parse(input: &str, now: chrono::NaiveDateTime) -> Option<Self> {
        let mut capture = Self::default();
        let mut kept = Vec::new();
        for token in input.split_whitespace() {
            if let Some(label) = token.strip_prefix('#').filter(|label| {
                !label.is_empty() && !label.starts_with('#') && !label.contains([',', '，'])
            }) {
                if !capture.labels.iter().any(|s| s == label) {
                    capture.labels.push(label.to_owned());
                }
            } else if matches!(token, "!1" | "!2" | "!3" | "!4") && capture.priority.is_none() {
                capture.priority = Some(token.as_bytes()[1] - b'0');
            } else {
                kept.push(token);
            }
        }
        capture.title = kept.join(" ");
        if let Some((title, day, time)) = dates::extract(&capture.title, now) {
            capture.title = title;
            capture.day = Some(day);
            capture.time = time;
        }
        if capture.title.is_empty()
            || (capture.day.is_none() && capture.priority.is_none() && capture.labels.is_empty())
        {
            return None;
        }
        Some(capture)
    }

    pub fn apply(&self, draft: &mut Draft) {
        draft.fields.title.clone_from(&self.title);
        if let Some(day) = self.day {
            draft.due = day.to_string();
            if let Some(time) = self.time {
                draft.due.push_str(&time.format("T%H:%M:%S").to_string());
            }
        }
        if let Some(priority) = self.priority {
            draft.fields.priority = priority;
        }
        if !self.labels.is_empty() {
            draft.labels = self.labels.join(", ");
        }
    }

    pub fn preview(&self, ui: &mut Ui, enabled: &mut bool, today: NaiveDate) {
        let mut parts = Vec::new();
        if let Some(day) = self.day {
            let week = calendar::WEEKDAYS[day.weekday().num_days_from_monday() as usize];
            let relative = match (day - today).num_days() {
                ..=-1 => "已过期 · ",
                0 => "今天 · ",
                1 => "明天 · ",
                2 => "后天 · ",
                _ => "",
            };
            parts.push(format!(
                "{relative}{} 周{week}",
                day.format("%Y年%-m月%-d日")
            ));
        }
        if let Some(time) = self.time {
            parts.push(
                time.format(if time.second() == 0 {
                    "%H:%M"
                } else {
                    "%H:%M:%S"
                })
                .to_string(),
            );
        }
        if let Some(priority) = self.priority {
            parts.push(if priority == 4 {
                "无优先级".to_string()
            } else {
                format!("{}优先级", priority_name(priority))
            });
        }
        for tag in &self.labels {
            parts.push(format!("#{tag}"));
        }
        ui.horizontal(|ui| {
            let label = if *enabled {
                "按原文添加"
            } else {
                "识别日期和标签"
            };
            let width = (ui.available_width() - 115.).max(40.);
            let (rect, response) = ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
            let summary = if *enabled {
                parts.join("  ·  ")
            } else {
                "保留输入的全部文字".into()
            };
            let color = if *enabled && self.day.is_some_and(|day| day < today) {
                palette().amber
            } else {
                palette().accent
            };
            text_line(ui, rect, &summary, 12.5, color);
            response.on_hover_text(summary);
            if ui.small_button(label).clicked() {
                *enabled = !*enabled;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(input: &str, today: NaiveDate) -> Option<Capture> {
        Capture::parse(input, today.and_hms_opt(23, 45, 37).unwrap())
    }
    #[test]
    fn chinese_time_prefix_does_not_consume_ordinary_titles() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        for (input, expected) in [
            ("明天下午三点半开会 #工作", "2027-01-01T15:30:00"),
            ("明早9：05开会", "2027-01-01T09:05:00"),
            ("周五 10:30 开会", "2027-01-01T10:30:00"),
            ("下周五上午9点15分开会", "2027-01-08T09:15:00"),
            ("今晚8点开会", "2026-12-31T20:00:00"),
            ("明天下午两点钟开会", "2027-01-01T14:00:00"),
        ] {
            let mut draft = Draft::new(1, String::new());
            parse(input, today).unwrap().apply(&mut draft);
            assert_eq!(draft.fields.title, "开会");
            assert_eq!(draft.due, expected);
        }
        for input in [
            "明天下午三点半",
            "10:30:00 文档",
            "三点 建议",
            "明天25点开会",
            "下午3点90分开会",
        ] {
            assert!(parse(input, today).is_none(), "{input}");
        }
    }

    #[test]
    fn captures_date_time_labels_and_priority_without_eating_plain_titles() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let parsed = parse("明天 9:05 整理 项目计划 #工作 !1 #工作", today).unwrap();
        let mut draft = Draft::new(7, String::new());
        parsed.apply(&mut draft);
        assert_eq!(draft.fields.title, "整理 项目计划");
        assert_eq!(draft.due, "2027-01-01T09:05:00");
        assert_eq!(draft.labels, "工作");
        assert_eq!(draft.fields.priority, 1);
        assert_eq!(draft.fields.project_id, 7);
        for text in [
            "今天",
            "!2 #工作",
            "#单独标签",
            "2026-02-30 非法日期",
            "2026-12-01-report 整理",
            "笔记 #",
            "保留  多个空格",
        ] {
            assert!(parse(text, today).is_none(), "{text}");
        }
    }

    #[test]
    fn recognizes_dates_in_a_sentence_without_spaces() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        for (input, title, due) in [
            ("今天买牛奶", "买牛奶", "2026-12-31"),
            ("明天开会", "开会", "2027-01-01"),
            ("明天开会 10:30", "开会", "2027-01-01T10:30:00"),
            ("10:30 明天 开会", "开会", "2027-01-01T10:30:00"),
            ("明天，上午10点开会", "开会", "2027-01-01T10:00:00"),
            ("下周复盘", "复盘", "2027-01-04"),
            ("15分钟后休息", "休息", "2027-01-01T00:00:00"),
            ("半小时后休息", "休息", "2027-01-01T00:15:00"),
            ("测试两小时后", "测试", "2027-01-01T01:45:00"),
            ("今天后台开发", "后台开发", "2026-12-31"),
            ("今天下午讨论细节", "下午讨论细节", "2026-12-31"),
            ("后天提交报告", "提交报告", "2027-01-02"),
            ("大后天复盘", "复盘", "2027-01-03"),
            ("补记昨天", "补记", "2026-12-30"),
            ("昨天，发票报销", "发票报销", "2026-12-30"),
            ("3天后交付", "交付", "2027-01-03"),
            ("两周后发版", "发版", "2027-01-14"),
            ("交报告下周一", "交报告", "2027-01-04"),
            ("下星期二下午两点一刻复查", "复查", "2027-01-05T14:15:00"),
            ("周末收拾房间", "收拾房间", "2027-01-02"),
            ("本周一复盘", "复盘", "2026-12-28"),
            ("提醒我明天下午3点开会", "提醒我开会", "2027-01-01T15:00:00"),
            ("明天下午 3:30 开会", "开会", "2027-01-01T15:30:00"),
            ("开会明晚8点半", "开会", "2027-01-01T20:30:00"),
            ("周五中午十一点半吃饭", "吃饭", "2027-01-01T11:30:00"),
            ("今天 10:30 交付", "交付", "2026-12-31T10:30:00"),
            ("2027年1月2日下午两点半开会", "开会", "2027-01-02T14:30:00"),
            ("二〇二七年一月二日交付", "交付", "2027-01-02"),
            ("提交2027-1-2", "提交", "2027-01-02"),
            ("2027.01.02 09:30 开会", "开会", "2027-01-02T09:30:00"),
            ("2027/1/2开会", "开会", "2027-01-02"),
            ("20270102 开会", "开会", "2027-01-02"),
            ("2027-01-02T19:45开会", "开会", "2027-01-02T19:45:00"),
            ("1月2号开会", "开会", "2027-01-02"),
            ("1/2 开会", "开会", "2027-01-02"),
            ("今年1月2日复盘", "复盘", "2026-01-02"),
            ("上个月整理数据", "整理数据", "2026-11-30"),
            ("下个月15号发工资", "发工资", "2027-01-15"),
            ("上月初整理合同", "整理合同", "2026-11-01"),
            ("上个月底结算", "结算", "2026-11-30"),
            ("明天整理上个月的账单", "整理上个月的账单", "2027-01-01"),
        ] {
            let parsed = parse(input, today).unwrap_or_else(|| panic!("{input}"));
            let mut draft = Draft::new(7, "2020-01-01".into());
            parsed.apply(&mut draft);
            assert_eq!(draft.fields.title, title, "{input}");
            assert_eq!(draft.due, due, "{input}");
        }
    }

    #[test]
    fn valid_calendar_days_only_and_explicit_year_wins() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 31).unwrap();
        for (s, expected) in [
            ("上个月 对账", "2024-02-29"),
            ("下个月 对账", "2024-04-30"),
            ("2月29日庆祝", "2028-02-29"),
            ("2024年2月29号补记", "2024-02-29"),
            ("3月31日整理", "2024-03-31"),
        ] {
            assert_eq!(parse(s, today).unwrap().day.unwrap().to_string(), expected);
        }
        for s in [
            "今天",
            "明天 #工作",
            "2025年2月29日复盘",
            "2027/13/01开会",
            "上个月31号复盘",
            "明天24:00开会",
            "后台开发",
            "后天",
            "重构后台接口",
            "v2027.01.02",
            "release-2027-01-22.zip",
            "https://example.com/2027/1/2",
            "更新 1.2.3 版本",
            "单号 1234567890",
            "会议 10:65",
            "明天14:30:78开会",
            "明天下午三点九十分开会",
        ] {
            assert!(parse(s, today).is_none(), "{s}");
        }
    }
}
