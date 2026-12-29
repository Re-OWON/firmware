# USB and SCPI of the original firmware

What the original firmware, version V8.8.2, does on USB. Ours differs; this page is for programs that must work with both. Found by
sending commands to an HDS307S and by running the original firmware in an emulator. Sure: yes for this version, unless a line says
otherwise. Other versions were not looked at.

## Connection

- USB id 5345:1234. Linux shows a serial port (`/dev/ttyUSB0`); 115200 baud, 8N1.
- A second USB mode shows the user drive as a disk.
- Our firmware is a USBTMC device with the id 5345:1235.

## Rules

- Upper-case letters are the short form: `:ACQ:MOD?` is `:ACQuire:MODe?`. Case does not matter. Nothing between short and long form is taken.
- A command starts with a colon; `CH1:DISP?` gets no answer.
- Of a line with several commands only the first one is answered.
- `*IDN?` is the only common command: `OWON,HDS307S,<serial>,V8.8.2`.
- An unknown command gets no answer and no error. There is no error queue.
- A line has at most 35 characters.

> [!WARNING]
> Two inputs stop the original firmware until the USB cable is pulled or the scope is switched off:
> - a `#` on its own: seen on an HDS307S
> - a `?` behind a command without a query: seen in the emulator only. These are `:SERial`, `:AUToseton`, `:Selfcorrec`, `:SECurity`, `:AUTocalibration`, `:VIDEO`, `:VOLFULL`, `:PRACTISE:KEYSET`, `:PRACTISE:ADCTest`, `:DOWNload:TXT`

## Commands

`<n>` is 1 or 2.

| command | form |
|---|---|
| `:CH<n>:DISPlay`, `:CH<n>:COUPling`, `:CH<n>:BANDwidth`, `:CH<n>:PROBe`, `:CH<n>:PROBe:UNIT`, `:CH<n>:SCALe`, `:CH<n>:OFFSet` | set, query |
| `:HORizontal:SCALe`, `:HORizontal:OFFSet`, `:HORizontal:COUNter`, `:HORizontal:REFResh`, `:HORizontal:XY` | set, query |
| `:ACQuire:MODe`, `:ACQuire:DEPMem` | set, query |
| `:DATa:WAVe:SCReen`, `:DATa:WAVe:SCReen:CH<n>`, `:DATa:WAVe:SCReen:HEAD` | query |
| `:TRIGger:STATus` | query |
| `:TRIGger:EDGe`, `:TRIGger:EDGe:LEVel`, `:TRIGger:EDGe:SOURce`, `:TRIGger:SINGle:EDGe`, `:TRIGger:SINGle:EDGe:LEVel`, `:TRIGger:SINGle:EDGe:SOURce`, `:TRIGger:COUPling`, `:TRIGger:SWEep`, `:TRIGger:SOURce` | set, query |
| `:MEASurement:DISPlay` | set, query |
| `:MEASurement:CH<n>:MAX`, `:MEASurement:CH<n>:MIN`, `:MEASurement:CH<n>:PKPK`, `:MEASurement:CH<n>:VAMP`, `:MEASurement:CH<n>:AVERage`, `:MEASurement:CH<n>:PERiod`, `:MEASurement:CH<n>:FREQuency`, `:MEASurement:CH<n>:RTime`, `:MEASurement:CH<n>:FTime`, `:MEASurement:CH<n>:PWIDth`, `:MEASurement:CH<n>:NWIDth`, `:MEASurement:CH<n>:RMS` | query |
| `:FUNCtion`, `:FUNCtion:FREQuency`, `:FUNCtion:PERiod`, `:FUNCtion:AMPLitude`, `:FUNCtion:OFFSet`, `:FUNCtion:HIGHt`, `:FUNCtion:LOW`, `:FUNCtion:SYMMetry`, `:FUNCtion:WIDTh`, `:FUNCtion:DTYCycle`, `:FUNCtion:RISing`, `:FUNCtion:FALing`, `:FUNCtion:BUZZer`, `:FUNCtion:LOAD` | set, query |
| `:CHANnel` | set, query |
| `:MODe` | set, query |
| `:MODel` | query |
| `:AUToseton` | set |
| `:Selfcorrec` | set |
| `:SHUTdown:TIMe` | set, query |
| `:DISPlay:BRIGhtness`, `:DISPlay:BACKlighttime`, `:DISPlay:MENutime` | set, query |
| `:DMM`, `:DMM:CONFigure`, `:DMM:CONFigure:VOLTage`, `:DMM:CONFigure:CURRent`, `:DMM:REL`, `:DMM:RANGe`, `:DMM:AUTo`, `:DMM:HOLD` | set, query |
| `:DMM:MEAS` | query |
| `:RUNNing` | set, query |

Further words exist for service at the factory: `:SERial`, `:SECurity`, `:AUTocalibration`, `:VIDEO`, `:VOLFULL`, and those below `:PRACTISE` and
`:DOWNload`. This page does not describe them, and our firmware does not have them.

## Screen data

| query | answer |
|---|---|
| `:DATa:WAVe:SCReen:HEAD?` | length, 4 bytes, low byte first; then the settings as JSON |
| `:DATa:WAVe:SCReen:CH<n>?` | length as above; then 600 signed bytes, one per point on the screen, 25 per division |

There is no command for the full record of 4000 or 8000 samples. `:DATa:WAVe:DEEP` of other OWON series gets no answer.

## Our firmware

The command words of our firmware are in `mcu/app/src/scpi_tree/mod.rs`, `TREE`. Its `:AUToseton`:

- Does what the [Auto key](../user/first-signal.md#3-auto) does, on the oscilloscope screen only; on another screen it is error -221.
- Sent again within 10 s after an end without a signal or without a frequency, it is the second press and searches longer.
- Ends within about 5 s. When no signal is found, all settings are as they were before the command.
- Any command that sets something ends a running search, and the settings from before it come back.
