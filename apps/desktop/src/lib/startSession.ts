import { startLiveSession, startRecordingFromPlan } from "@/lib/ipc";
import type { PickerSelection } from "@/components/ModePickerModal";

/** What the surface opening the picker knows about the call, independent of
 *  what the founder chose inside it. */
export interface StartCallSurface {
  /** Pre-composed title (meeting name + date). Ignored when a plan is
   *  chosen — a plan already carries the title the founder gave it. */
  title?: string;
  attendeeEmails?: string[];
  calendarEventId?: string;
}

/** Start a call from a `ModePickerModal` selection, whichever surface opened
 *  it. Two backing commands, one entry point:
 *
 *  - a chosen plan REUSES that planned session's row, so its agenda,
 *    duration, notes, and attachments are already attached to the session
 *    the coach is about to run against — plus whatever this surface knows;
 *  - otherwise a fresh session is minted from the picked mode.
 *
 *  Every fresh-start surface routes through here so the two paths can't
 *  drift on which context they forward. Returns the live session id.
 */
export async function startCallFromPicker(
  selection: PickerSelection,
  surface: StartCallSurface = {},
): Promise<string> {
  const { mode, context, planId } = selection;
  if (planId) {
    return startRecordingFromPlan(planId, {
      callContext: context?.notes,
      companyDomain: context?.company,
      attendeeEmails: surface.attendeeEmails,
      calendarEventId: surface.calendarEventId,
    });
  }
  return startLiveSession({
    title: surface.title,
    mode,
    callContext: context?.notes,
    companyDomain: context?.company,
    attendeeEmails: surface.attendeeEmails,
    calendarEventId: surface.calendarEventId,
  });
}
