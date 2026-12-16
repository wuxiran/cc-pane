// 通知卡片窗口里各按钮的动作。窗口读不到主窗口 store，凡是要动布局的都发事件请主窗口代办。
import { emitTo } from "@tauri-apps/api/event";
import {
  NOTIFY_POPUP_GO_TO_LAYOUT_EVENT,
  NOTIFY_POPUP_POP_OUT_EVENT,
  NOTIFY_POPUP_REQUEST_DIRECTORY_EVENT,
  NOTIFY_POPUP_VIEW_EVENT,
  notifyPopupService,
  type NotifyPopupCard,
} from "@/services/notifyPopupService";
import { terminalService } from "@/services/terminalService";

const MAIN_WINDOW = "main";

/** 查看：主窗口唤到前台并定位到该会话，然后关掉这张卡。 */
export async function viewCard(card: NotifyPopupCard): Promise<void> {
  await emitTo(MAIN_WINDOW, NOTIFY_POPUP_VIEW_EVENT, { sessionId: card.sessionId });
  await notifyPopupService.dismiss(card.id);
}

/** 弹出终端：请主窗口把该会话所在标签弹成独立窗口（已弹出则聚焦），然后关掉这张卡。 */
export async function popOutCard(card: NotifyPopupCard): Promise<void> {
  await emitTo(MAIN_WINDOW, NOTIFY_POPUP_POP_OUT_EVENT, { sessionId: card.sessionId });
  await notifyPopupService.dismiss(card.id);
}

/** 去布局：请主窗口切到该会话所在布局并聚焦（已弹出的标签先收回主窗口），然后关掉这张卡。 */
export async function goToLayoutCard(card: NotifyPopupCard): Promise<void> {
  await emitTo(MAIN_WINDOW, NOTIFY_POPUP_GO_TO_LAYOUT_EVENT, { sessionId: card.sessionId });
  await notifyPopupService.dismiss(card.id);
}

export async function dismissCard(card: Pick<NotifyPopupCard, "id">): Promise<void> {
  await notifyPopupService.dismiss(card.id);
}

export async function dismissCards(cards: ReadonlyArray<Pick<NotifyPopupCard, "id">>): Promise<void> {
  await Promise.all(cards.map((card) => notifyPopupService.dismiss(card.id)));
}

/** 继续提问 / 回复：与主窗口通知卡同一条提交路径（submitToSession 自带回车）。 */
export async function replyToCard(card: NotifyPopupCard, text: string): Promise<void> {
  await terminalService.submitToSession(card.sessionId, text);
}

export async function requestDirectory(): Promise<void> {
  await emitTo(MAIN_WINDOW, NOTIFY_POPUP_REQUEST_DIRECTORY_EVENT);
}
