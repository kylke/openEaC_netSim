// SPDX-License-Identifier: Apache-2.0
// An outside tool that follows SIL Kit's virtual time, for tests/silkit.rs:
//
//     clocked <registry> <name> <bus> <step us> <steps> <id> [dynamic|fails]
//
// It starts and stops together with the others. In each of its steps it sends
// the frame <id> with the number of the step, and prints "<time us> <id>" for
// each frame it received that was sent before the step. After <steps> steps (0:
// never) it stops the run. It prints "late" for a frame sent before a step it
// has already begun: SIL Kit promises there is none. With `dynamic`, it asks
// for steps of changing sizes; with `fails`, it reports an error before the start.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "silkit/capi/SilKit.h"

#define QUEUE 100000

static struct
{
    uint64_t time_ns;
    uint32_t id;
} queue[QUEUE];
static size_t queued;
static uint64_t begun_ns;
static uint64_t steps, last_step;
static uint32_t own_id;
static const char* option = "";
static SilKit_CanController* can;
static SilKit_LifecycleService* lifecycle;

static void check(const char* what, SilKit_ReturnCode code)
{
    if (code != SilKit_ReturnCode_SUCCESS)
    {
        fprintf(stderr, "%s: %s\n", what, SilKit_GetLastErrorString());
        exit(1);
    }
}

static void received(void* context, SilKit_CanController* controller, SilKit_CanFrameEvent* event)
{
    (void)context;
    (void)controller;
    if (steps > 0 && event->timestamp < begun_ns)
        puts("late");
    if (queued < QUEUE)
    {
        queue[queued].time_ns = event->timestamp;
        queue[queued++].id = event->frame->id;
    }
}

static void ready(void* context, SilKit_LifecycleService* service)
{
    (void)context;
    if (strcmp(option, "fails") == 0)
    {
        check("report", SilKit_LifecycleService_ReportError(service, "no model"));
        return;
    }
    check("start", SilKit_CanController_Start(can));
}

// Runs in the same thread as `received`.
static void step(void* context, SilKit_TimeSyncService* time_sync, SilKit_NanosecondsTime now, SilKit_NanosecondsTime duration)
{
    size_t kept = 0;
    uint8_t data[4];
    SilKit_CanFrame frame;
    (void)context;
    (void)time_sync;
    (void)duration;
    begun_ns = now;
    for (size_t i = 0; i < queued; i++)
    {
        if (queue[i].time_ns < now)
            printf("%llu %x\n", (unsigned long long)(queue[i].time_ns / 1000), (unsigned)queue[i].id);
        else
            queue[kept++] = queue[i];
    }
    queued = kept;
    fflush(stdout);
    memcpy(data, &steps, sizeof data);
    SilKit_Struct_Init(SilKit_CanFrame, frame);
    frame.id = own_id;
    frame.dlc = sizeof data;
    frame.data.data = data;
    frame.data.size = sizeof data;
    check("send", SilKit_CanController_SendFrame(can, &frame, NULL));
    if (++steps == last_step)
        check("stop", SilKit_LifecycleService_Stop(lifecycle, "done"));
}

int main(int argc, char** argv)
{
    SilKit_ParticipantConfiguration* config = NULL;
    SilKit_Participant* participant = NULL;
    SilKit_LifecycleConfiguration together;
    SilKit_TimeSyncService* time_sync = NULL;
    SilKit_ParticipantState state;
    SilKit_HandlerId id;

    if (argc != 7 && argc != 8)
        return 2;
    if (argc == 8)
        option = argv[7];
    last_step = strtoull(argv[5], NULL, 10);
    own_id = (uint32_t)strtoul(argv[6], NULL, 16);
    check("configuration", SilKit_ParticipantConfiguration_FromString(
                               &config, strcmp(option, "dynamic") == 0
                                            ? "{\"Logging\": {\"Sinks\": []}, \"Experimental\": {\"TimeSynchronization\": "
                                              "{\"DynamicSimulationStep\": true}}}"
                                            : "{\"Logging\": {\"Sinks\": []}}"));
    check("participant", SilKit_Participant_Create(&participant, config, argv[2], argv[1]));
    check("controller", SilKit_CanController_Create(&can, participant, "CAN", argv[3]));
    check("handler", SilKit_CanController_AddFrameHandler(can, NULL, received, SilKit_Direction_Receive, &id));
    SilKit_Struct_Init(SilKit_LifecycleConfiguration, together);
    together.operationMode = SilKit_OperationMode_Coordinated;
    check("lifecycle", SilKit_LifecycleService_Create(&lifecycle, participant, &together));
    check("ready", SilKit_LifecycleService_SetCommunicationReadyHandler(lifecycle, NULL, ready));
    check("time", SilKit_TimeSyncService_Create(&time_sync, lifecycle));
    check("step", SilKit_TimeSyncService_SetSimulationStepHandler(time_sync, NULL, step, strtoull(argv[4], NULL, 10) * 1000));
    check("run", SilKit_LifecycleService_StartLifecycle(lifecycle));
    check("wait", SilKit_LifecycleService_WaitForLifecycleToComplete(lifecycle, &state));
    check("destroy", SilKit_Participant_Destroy(participant));
    printf("ended after %llu steps\n", (unsigned long long)steps);
    return 0;
}
