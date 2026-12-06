//! Slide the sidebar from its last painted width, independently of keyboard focus.

use std::time::Duration;
use tokio::time::Instant;

use crate::tui::FrameRequester;
use crate::tui::TARGET_FRAME_INTERVAL;

const SLIDE_DURATION: Duration = Duration::from_millis(180);

#[derive(Clone, Debug, Default)]
pub(super) struct PaneMotion {
    fraction: f64,
    target: f64,
    slide: Option<(Instant, f64)>,
}

impl PaneMotion {
    /// Without a frame requester, snap to the target immediately.
    pub(super) fn advance(&mut self, open: bool, frames: Option<FrameRequester>) -> f64 {
        self.advance_to(f64::from(open), frames)
    }

    /// `target` 和返回值使用同一单位：右侧栏传入 0/1，工作区传入终端列数。
    /// 改变目标时从上次画出的值重新开始；有 `frames` 才会按帧推进，否则立即到位。
    pub(super) fn advance_to(&mut self, target: f64, frames: Option<FrameRequester>) -> f64 {
        if self.target != target {
            self.target = target;
            self.slide = Some((Instant::now(), self.fraction));
        }
        if let (Some((start, from)), Some(frames)) = (self.slide, frames) {
            let progress = start.elapsed().as_secs_f64() / SLIDE_DURATION.as_secs_f64();
            if progress < 1.0 && from != target {
                let eased = progress * progress * (3.0 - 2.0 * progress);
                self.fraction = from + (target - from) * eased;
                frames.schedule_frame_in(TARGET_FRAME_INTERVAL);
                return self.fraction;
            }
        }
        self.slide = None;
        self.fraction = target;
        target
    }

    /// 当前值已经到达目标，后续不再需要本动画主动请求帧。
    pub(super) fn is_settled(&self) -> bool {
        self.slide.is_none()
    }
}
