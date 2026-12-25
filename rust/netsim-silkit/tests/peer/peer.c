// SPDX-License-Identifier: Apache-2.0
// An outside tool for tests/silkit.rs, written against SIL Kit's own headers:
//
//     peer <registry> <name> <bus>
//
// It joins one CAN bus, prints "ready", then "<id> <flags> <data>" (hex) for
// each frame it receives. For each line "<id> <flags> <data or ->" on stdin it
// sends a frame. It leaves at the end of stdin.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "silkit/capi/SilKit.h"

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
    char line[2 * 64 + 32];
    const SilKit_CanFrame* frame = event->frame;
    int n = snprintf(line, sizeof line, "%x %x ", (unsigned)frame->id, (unsigned)frame->flags);
    (void)context;
    (void)controller;
    for (size_t i = 0; i < frame->data.size && i < 64; i++)
        n += snprintf(line + n, sizeof line - (size_t)n, "%02x", frame->data.data[i]);
    puts(line);
    fflush(stdout);
}

int main(int argc, char** argv)
{
    SilKit_ParticipantConfiguration* config = NULL;
    SilKit_Participant* participant = NULL;
    SilKit_CanController* can = NULL;
    SilKit_HandlerId id;
    unsigned can_id, flags;
    char hex[129];

    if (argc != 4)
        return 2;
    check("configuration", SilKit_ParticipantConfiguration_FromString(&config, "{\"Logging\": {\"Sinks\": []}}"));
    check("participant", SilKit_Participant_Create(&participant, config, argv[2], argv[1]));
    check("controller", SilKit_CanController_Create(&can, participant, "CAN", argv[3]));
    check("handler", SilKit_CanController_AddFrameHandler(can, NULL, received, SilKit_Direction_Receive, &id));
    check("start", SilKit_CanController_Start(can));
    puts("ready");
    fflush(stdout);
    while (scanf("%x %x %128s", &can_id, &flags, hex) == 3)
    {
        uint8_t data[64];
        size_t n = 0;
        SilKit_CanFrame frame;
        for (; hex[0] != '-' && 2 * n + 1 < strlen(hex); n++)
        {
            unsigned byte;
            sscanf(hex + 2 * n, "%2x", &byte);
            data[n] = (uint8_t)byte;
        }
        SilKit_Struct_Init(SilKit_CanFrame, frame);
        frame.id = can_id;
        frame.flags = flags;
        frame.dlc = (uint16_t)n;
        frame.data.data = data;
        frame.data.size = n;
        check("send", SilKit_CanController_SendFrame(can, &frame, NULL));
    }
    check("destroy", SilKit_Participant_Destroy(participant));
    return 0;
}
