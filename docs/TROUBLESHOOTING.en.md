# Troubleshooting

## Printer is not found or does not connect

- Check LAN Only Mode and the shared local network.
- Make sure the IP address and password match the printer's current settings.
- Check whether a firewall is blocking the local MQTT connection on port 1883.
- Refresh the state after enabling LAN mode.

## Recording does not finish automatically

Automatic completion waits for the complete selected grid, stable points, stopped movement and an idle printer. If calibration is finished, wait for the movement to stop and click **Завершить и построить карту**.

Do not close the application during recording unless necessary. After a restart, an unfinished capture is marked with the corresponding status.

## Capture fails validation

Make sure recording started before calibration and continued until it finished. Check the selected grid and that the connection did not drop. Do not modify the source JSONL: keep it for diagnostics.

## A point stands out on the map

Remove plastic and foreign objects, clean the plate and repeat the measurement without changing the bed position. The application flags anomalies but does not substitute values. Do not use screw guidance until the cause of the anomaly is eliminated.

## Repeated measurements differ

Compare the conditions: temperature, heating time, plate orientation and surface cleanliness. Use **Абсолютные Z** mode and the point-by-point difference. A small difference does not necessarily mean an analysis error.

## HTML map does not load

Built-in maps work without the internet. Exported HTML maps require access to the Plotly CDN. CSV and JSON remain available independently of the browser.

## Where to find the log

Open **Журнал** in the application. Before publishing the log, remove local-network details and other confidential data.
